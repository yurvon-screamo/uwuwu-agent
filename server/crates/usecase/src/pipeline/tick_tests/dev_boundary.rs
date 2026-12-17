//! Компакт дева на границе плана (#1993): доставка вердикта в ту же
//! сессию, геометрия саммари, ретраи и границы.

use super::*;
use crate::pipeline::stall_gates::StallAct;
use crate::pipeline::tick::CupGate;

fn boundary_usecase(
    rows: Vec<Task>,
    comments: Vec<CommentRef>,
    sessions: FakeSessions,
    state: Arc<MemState>,
) -> (TickUseCase, Arc<FakeBoard>, Arc<FakeSessions>) {
    let (usecase, board, sessions, _) = fixture_usecase_with_models(
        rows,
        comments,
        state,
        Arc::new(FixedClock),
        sessions,
        Arc::new(crate::spawn_models::models_fixture()),
    );
    (usecase, board, sessions)
}

fn boundary_task(number: u64, session: &str) -> Task {
    let mut task = task(number, Status::InProgress);
    let mut fields = TaskFields::default();
    fields.set_session(Slot::Dev, uwuwu_domain::SessionRef::parse(session).unwrap());
    task.apply_fields(fields);
    task
}

fn verdict_body(prompt: &str) -> bool {
    prompt.contains("approve: план ок")
}

/// Форма обычного wakeup — отличает его от граничного промпта, который
/// тоже несёт текст вердикта из сырого хвоста.
fn wakeup_body(prompt: &str, number: u64) -> bool {
    prompt.contains(&format!("Wakeup: new comments on task #{number}:"))
}

struct LongClock;

impl crate::ports::Clock for LongClock {
    fn utc_minute(&self) -> uwuwu_domain::UtcMinute {
        uwuwu_domain::UtcMinute {
            minute_of_day: 100,
            weekday: 3,
        }
    }

    fn now_ms(&self) -> u64 {
        20 * 60_000
    }
}

struct QuietClock;

impl crate::ports::Clock for QuietClock {
    fn utc_minute(&self) -> uwuwu_domain::UtcMinute {
        uwuwu_domain::UtcMinute {
            minute_of_day: 100,
            weekday: 3,
        }
    }

    fn now_ms(&self) -> u64 {
        16 * 60_000
    }
}

#[tokio::test]
async fn boundary_compacts_and_delivers_verdict_to_same_session() {
    // Ход саммари уводит активность вперёд вердикта (5000 > 3000): обычный
    // wakeup отбросил бы коммент по own-срезу ADR-050.
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((70, Status::ReviewPlan));
    state.set_last_comment_id_for("B", 70, Slot::Dev, "ses_boundary", "old");
    state.mark_own_comment("verdict", 3000);
    let comments = vec![
        CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "old".into(),
            created_ms: 1000,
            database_id: None,
            body: "старое".into(),
        },
        CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "verdict".into(),
            created_ms: 3000,
            database_id: None,
            body: "approve: план ок".into(),
        },
    ];
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    let (usecase, _, sessions) = boundary_usecase(
        vec![boundary_task(70, "ses_boundary")],
        comments,
        sessions,
        state.clone(),
    );

    let outcome = usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(
        sessions.compacted.lock().unwrap().as_slice(),
        ["ses_boundary"],
        "ровно одна компакция сессии дева"
    );
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "один промпт в ту же сессию: {prompts:?}");
    assert!(
        prompts[0].starts_with("ses_boundary|"),
        "промпт адресован компактнутой сессии"
    );
    assert!(
        prompts[0].contains("stage=developer/dev"),
        "штатный спавн-промпт дева — фаза реализации, не design"
    );
    assert!(
        verdict_body(&prompts[0]),
        "текст вердикта доставлен с промптом: {prompts:?}"
    );
    assert!(
        !prompts[0].contains("Tester-fail cycle"),
        "без fail-состояния указатель среза спавна не печатается (#2687): {prompts:?}"
    );
    assert_eq!(outcome.spawns_done, 0, "новая сессия не спавнится");
    assert_eq!(
        state.dev_boundary("B", 70),
        None,
        "запись снята успешной доставкой"
    );
}

#[tokio::test]
async fn fasttrack_entry_does_not_compact_dev_session() {
    let state = Arc::new(MemState(Mutex::default()));
    state.0.lock().unwrap().statuses.push((71, Status::Design));
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    let (usecase, _, sessions) = boundary_usecase(
        vec![boundary_task(71, "ses_fast")],
        Vec::default(),
        sessions,
        state.clone(),
    );

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "фасттрек без approve не компактит"
    );
    assert_eq!(state.dev_boundary("B", 71), None);
}

#[tokio::test]
async fn prompt_failure_counts_step_and_keeps_admission() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((72, Status::InProgress));
    state.set_dev_boundary("B", 72, Some((0, true)));
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    sessions.prompt_fails = true;
    let (usecase, _, sessions) = boundary_usecase(
        vec![boundary_task(72, "ses_retry")],
        Vec::default(),
        sessions,
        state.clone(),
    );

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        state.dev_boundary("B", 72),
        Some((1, true)),
        "отказ промпта увеличивает счётчик, адмиссия сохранена"
    );
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "после адмиссии компакция не повторяется"
    );
}

#[tokio::test]
async fn admitted_retry_delivers_verdict_without_second_compact() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((75, Status::InProgress));
    state.set_dev_boundary("B", 75, Some((1, true)));
    let comments = vec![CommentRef {
        actor_kind: String::new(),
        actor_ref: None,
        channel: crate::ports::CommentChannel::System,
        id: "verdict".into(),
        created_ms: 3000,
        database_id: None,
        body: "approve: план ок".into(),
    }];
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    let (usecase, _, sessions) = boundary_usecase(
        vec![boundary_task(75, "ses_retry")],
        comments,
        sessions,
        state.clone(),
    );

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();
    let prompts = sessions.prompts.lock().unwrap();
    assert!(
        prompts.iter().any(|p| verdict_body(p)),
        "повторный промпт несёт текст вердикта: {prompts:?}"
    );
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "вторая компакция не идёт"
    );
    assert_eq!(state.dev_boundary("B", 75), None);
}

#[tokio::test]
async fn admission_give_up_posts_without_duplicating_verdict() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((73, Status::InProgress));
    state.set_dev_boundary("B", 73, Some((2, false)));
    let comments = vec![CommentRef {
        actor_kind: String::new(),
        actor_ref: None,
        channel: crate::ports::CommentChannel::System,
        id: "verdict".into(),
        created_ms: 3000,
        database_id: None,
        body: "approve: план ок".into(),
    }];
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    sessions.compact_fails = true;
    let (usecase, board, sessions) = boundary_usecase(
        vec![boundary_task(73, "ses_giveup")],
        comments,
        sessions,
        state.clone(),
    );

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    let log = board.log.lock().unwrap();
    let post = log
        .iter()
        .find(|line| line.starts_with("comment#73="))
        .expect("запасной пост опубликован");
    assert!(
        post.contains("Implementation phase"),
        "пост даёт свежий носитель: {post}"
    );
    assert!(
        !verdict_body(post),
        "до адмиссии обычный wakeup доставит вердикт сам — без дубля"
    );
    assert_eq!(
        state.dev_boundary("B", 73),
        None,
        "запись снята после поста"
    );
    drop(log);
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(
        prompts.len(),
        1,
        "свежий вердикт доезжает обычным wakeup в том же вызове: {prompts:?}"
    );
    assert!(
        verdict_body(&prompts[0]) && wakeup_body(&prompts[0], 73),
        "промпт формы обычного wakeup несёт текст вердикта: {prompts:?}"
    );
}

#[tokio::test]
async fn full_cup_defers_boundary_delivery_and_keeps_record() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((76, Status::ReviewPlan));
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    sessions
        .extra
        .lock()
        .unwrap()
        .push(crate::ports::SessionInfo {
            id: "ses_other_busy".into(),
            parent_id: None,
            title: String::new(),
            agent: String::new(),
            directory: String::new(),
            updated_ms: 0,
            outcome: String::new(),
            total_tokens: 0,
            busy: true,
        });
    let (usecase, _, sessions) = boundary_usecase(
        vec![boundary_task(76, "ses_cup")],
        Vec::default(),
        sessions,
        state.clone(),
    );

    let outcome = usecase.run(&plan(Mode::Live, 1)).await.unwrap();

    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "при полном капе компакта нет"
    );
    assert!(sessions.prompts.lock().unwrap().is_empty());
    assert_eq!(
        outcome.wakeups_deferred, 1,
        "доставка отложена, не потеряна"
    );
    assert!(
        state.dev_boundary("B", 76).is_some(),
        "запись открыта — ретрай на свободном тике"
    );
}

#[tokio::test]
async fn unknown_liveness_keeps_boundary_record_without_compacting() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((77, Status::ReviewPlan));
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    sessions.liveness_unknown = true;
    let (usecase, _, sessions) = boundary_usecase(
        vec![boundary_task(77, "ses_unknown")],
        Vec::default(),
        sessions,
        state.clone(),
    );

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert!(sessions.compacted.lock().unwrap().is_empty());
    assert!(
        state.dev_boundary("B", 77).is_some(),
        "Unknown — ретрай доставки, запись открыта"
    );
}

#[tokio::test]
async fn respawn_clears_boundary_record_before_new_prompt() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((78, Status::ReviewPlan));
    // Запись уже открыта (CUP держал доставку) — именно тут спавн обязан
    // её снять, иначе следующий тик компактит только что созданную сессию.
    state.set_dev_boundary("B", 78, Some((0, false)));
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_dead".into());
    let (usecase, _, sessions) = boundary_usecase(
        vec![boundary_task(78, "ses_dead")],
        Vec::default(),
        sessions,
        state.clone(),
    );

    let outcome = usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(outcome.spawns_done, 1, "мёртвая ячейка зареспавнена");
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "свежая сессия не компактится"
    );
    assert_eq!(state.dev_boundary("B", 78), None, "запись снята спавном");
    usecase.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "второй тик не компактит свежую сессию"
    );
}

#[tokio::test]
async fn post_failure_keeps_record_at_limit_and_retries_only_post() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((79, Status::InProgress));
    state.set_dev_boundary("B", 79, Some((3, true)));
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    let comments = vec![CommentRef {
        actor_kind: String::new(),
        actor_ref: None,
        channel: crate::ports::CommentChannel::System,
        id: "verdict".into(),
        created_ms: 3000,
        database_id: None,
        body: "approve: план ок".into(),
    }];
    let (mut usecase, board, sessions) = boundary_usecase(
        vec![boundary_task(79, "ses_post")],
        comments,
        sessions,
        state.clone(),
    );
    board.comment_fails.store(true, Ordering::Relaxed);

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        state.dev_boundary("B", 79),
        Some((3, true)),
        "отказ поста держит запись на пределе"
    );
    assert!(
        board.log.lock().unwrap().is_empty(),
        "пост не опубликован — в логе нет коммента"
    );

    // Второй тик: пост проходит, компакция не повторяется, а свежий
    // вердикт доезжает обычным wakeup в том же вызове (внутренний None).
    board.comment_fails.store(false, Ordering::Relaxed);
    usecase.clock = Arc::new(LongClock);
    usecase.run(&plan(Mode::Live, 7)).await.unwrap();
    let posts = board
        .log
        .lock()
        .unwrap()
        .iter()
        .filter(|l| l.starts_with("comment#79="))
        .count();
    assert_eq!(posts, 1, "второй тик публикует только пост");
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "после адмиссии компакция не повторяется"
    );
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(
        prompts.len(),
        1,
        "свежий вердикт доставлен в том же вызове: {prompts:?}"
    );
    assert!(
        verdict_body(&prompts[0]) && wakeup_body(&prompts[0], 79),
        "промпт формы обычного wakeup несёт текст вердикта: {prompts:?}"
    );
    assert_eq!(state.dev_boundary("B", 79), None);
}

#[tokio::test]
async fn boundary_record_suppresses_stall_ping_on_dev_slot() {
    let state = Arc::new(MemState(Mutex::default()));
    state.set_dev_boundary("B", 80, Some((0, true)));
    let mut sessions = FakeSessions::new();
    // Idle-сессия: 16 минут тишины открывают мягкий пинг прямым промптом.
    sessions.idle_reply = true;
    sessions.activity_ms = Some(0);
    let (mut usecase, _, _) = boundary_usecase(
        vec![boundary_task(80, "ses_stall")],
        Vec::default(),
        sessions,
        state,
    );
    usecase.clock = Arc::new(QuietClock);

    // Прямой вызов сталл-прохода: доставка границы в этом тике закрыла бы
    // запись, и подавление не на чём было бы проверить.
    let task = boundary_task(80, "ses_stall");
    let cup = CupGate {
        policy: plan(Mode::Live, 7).policy,
        active_now: 0,
    };
    let mut outcome = TickOutcome::default();

    let act = usecase
        .stall_pass(&board_plan(), &task, cup, &mut outcome)
        .await
        .unwrap();

    assert_ne!(act, StallAct::SoftPinged, "мягкий пинг подавлен записью");
    assert_ne!(act, StallAct::Pinged, "классический пинг не идёт");

    // Контроль геометрии: без записи тот же вызов обязан отправить мягкий
    // пинг — иначе первый ассерт ничего не охраняет.
    let (mut control, _, _) = boundary_usecase(
        vec![boundary_task(80, "ses_stall")],
        Vec::default(),
        FakeSessions {
            idle_reply: true,
            activity_ms: Some(0),
            ..FakeSessions::new()
        },
        Arc::new(MemState(Mutex::default())),
    );
    control.clock = Arc::new(QuietClock);
    let mut control_out = TickOutcome::default();
    let control_act = control
        .stall_pass(&board_plan(), &task, cup, &mut control_out)
        .await
        .unwrap();
    assert_eq!(
        control_act,
        StallAct::SoftPinged,
        "без записи мягкий пинг идёт — раскладка видит подавление"
    );
}

#[tokio::test]
async fn session_not_found_routes_to_loss_instead_of_retry_counter() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((81, Status::InProgress));
    state.set_dev_boundary("B", 81, Some((0, true)));
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    sessions.prompt_lost_all = true;
    let (usecase, _, sessions) = boundary_usecase(
        vec![boundary_task(81, "ses_lost")],
        Vec::default(),
        sessions,
        state.clone(),
    );

    let _outcome = usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert!(
        !sessions.spawned.lock().unwrap().is_empty(),
        "потеря сессии маршрутизирована resurrection-пути"
    );
}

#[tokio::test]
async fn approve_after_pause_marks_boundary_without_adjacent_phase() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((82, Status::NeedsAttention));
    state.set_review_verdict("B", 82, Some(uwuwu_domain::ReviewVerdict::Approve));
    let mut task = boundary_task(82, "ses_pause");
    let mut fields = TaskFields::default();
    fields.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_pause").unwrap(),
    );
    fields.set_session(
        Slot::PlanReview,
        uwuwu_domain::SessionRef::parse("ses_plan").unwrap(),
    );
    task.apply_fields(fields);
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    sessions.activity_ms = Some(5000);
    let comments = vec![CommentRef {
        actor_kind: String::new(),
        actor_ref: None,
        channel: crate::ports::CommentChannel::System,
        id: "verdict".into(),
        created_ms: 3000,
        database_id: None,
        body: "approve: план ок".into(),
    }];
    let (usecase, _, sessions) = boundary_usecase(vec![task], comments, sessions, state.clone());

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(
        sessions.compacted.lock().unwrap().as_slice(),
        ["ses_pause"],
        "approve после Needs attention компактит — тик пропустил Plan review"
    );
}

#[tokio::test]
async fn plan_reviewer_activity_at_verdict_time_marks_boundary() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((89, Status::NeedsAttention));
    state.set_review_verdict("B", 89, Some(uwuwu_domain::ReviewVerdict::Approve));
    let mut task = boundary_task(89, "ses_equal");
    let mut fields = TaskFields::default();
    fields.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_equal").unwrap(),
    );
    fields.set_session(
        Slot::PlanReview,
        uwuwu_domain::SessionRef::parse("ses_plan").unwrap(),
    );
    task.apply_fields(fields);
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    sessions.activity_ms = Some(3000);
    let comments = vec![CommentRef {
        actor_kind: String::new(),
        actor_ref: None,
        channel: crate::ports::CommentChannel::System,
        id: "verdict".into(),
        created_ms: 3000,
        database_id: None,
        body: "approve: план ок".into(),
    }];
    let (usecase, _, sessions) = boundary_usecase(vec![task], comments, sessions, state);

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(
        sessions.compacted.lock().unwrap().as_slice(),
        ["ses_equal"],
        "активность ровно во время вердикта — включённый край границы"
    );
}

async fn assert_no_boundary_compaction(number: u64, prev: Status, with_verdict: bool, why: &str) {
    let state = Arc::new(MemState(Mutex::default()));
    state.0.lock().unwrap().statuses.push((number, prev));
    if with_verdict {
        state.set_review_verdict("B", number, Some(uwuwu_domain::ReviewVerdict::Approve));
    }
    // Все доказательства границы на месте: вердикт, коммент и активная
    // план-сессия. Отказ обязан прийти только из проверяемой строки детекта.
    let mut task = boundary_task(number, "ses_fix");
    let mut fields = TaskFields::default();
    fields.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_fix").unwrap(),
    );
    fields.set_session(
        Slot::PlanReview,
        uwuwu_domain::SessionRef::parse("ses_plan").unwrap(),
    );
    task.apply_fields(fields);
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    sessions.activity_ms = Some(5000);
    let comments = vec![CommentRef {
        actor_kind: String::new(),
        actor_ref: None,
        channel: crate::ports::CommentChannel::System,
        id: "verdict".into(),
        created_ms: 3000,
        database_id: None,
        body: "approve: план ок".into(),
    }];
    let (usecase, _, sessions) = boundary_usecase(vec![task], comments, sessions, state);

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert!(sessions.compacted.lock().unwrap().is_empty(), "{why}");
}

#[tokio::test]
async fn approve_from_code_fix_round_does_not_compact() {
    assert_no_boundary_compaction(
        83,
        Status::ReviewResult,
        true,
        "код-фикс сохраняет историю реализации",
    )
    .await;
}

#[tokio::test]
async fn needs_attention_return_without_verdict_does_not_compact_dev() {
    assert_no_boundary_compaction(
        88,
        Status::NeedsAttention,
        false,
        "возврат из паузы без вердикта не компактит",
    )
    .await;
}

/// Срез D (#2271): возврат Needs attention → In Progress доставляет
/// промпт реализации со свежим хвостом (ответ владельца) в ту же
/// сессию дева — и никакой компакции.
#[tokio::test]
async fn needs_attention_return_delivers_prompt_without_compaction() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((89, Status::NeedsAttention));
    state.set_last_comment_id_for("B", 89, Slot::Dev, "ses_dev", "old");
    let comments = vec![
        CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "old".into(),
            created_ms: 1000,
            database_id: None,
            body: "старое".into(),
        },
        CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "owner".into(),
            created_ms: 3000,
            database_id: None,
            body: "ответ владельца: делай дальше".into(),
        },
    ];
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    let (usecase, _, sessions) = boundary_usecase(
        vec![boundary_task(89, "ses_dev")],
        comments,
        sessions,
        state.clone(),
    );

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "возврат из паузы не компактит сессию дева"
    );
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "один промпт доставки: {prompts:?}");
    assert!(
        prompts[0].contains("Implementation phase"),
        "промпт реализации, не wakeup-шаблон: {prompts:?}"
    );
    assert!(
        prompts[0].contains("ответ владельца: делай дальше"),
        "текст ответа владельца в хвосте: {prompts:?}"
    );
    assert!(
        !wakeup_body(&prompts[0], 89),
        "доставка идёт граничным путём, не обычным wakeup: {prompts:?}"
    );
    assert!(
        !prompts[0].contains("Tester-fail cycle"),
        "без fail-состояния указатель среза спавна не печатается (#2687): {prompts:?}"
    );
    assert_eq!(
        state.dev_resume("B", 89),
        None,
        "запись dev_resume снята доставкой"
    );
}

/// Срез D: без свежего коммента возврат всё равно доставляет промпт
/// реализации — правило не требует вердикта и не требует хвоста.
#[tokio::test]
async fn needs_attention_return_without_fresh_comment_delivers_prompt() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((90, Status::NeedsAttention));
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    let (usecase, _, sessions) = boundary_usecase(
        vec![boundary_task(90, "ses_dev")],
        vec![],
        sessions,
        state.clone(),
    );

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(
        prompts.len(),
        1,
        "промпт доставлен и без хвоста: {prompts:?}"
    );
    assert!(prompts[0].contains("Implementation phase"), "{prompts:?}");
    assert!(sessions.compacted.lock().unwrap().is_empty());
    assert_eq!(state.dev_resume("B", 90), None);
}

/// Срез D: CUP-held удерживает запись; следующий тик со свободным
/// капом доставляет (prev уже In Progress — запись не пересоздаётся).
#[tokio::test]
async fn needs_attention_return_cup_held_retains_resume_record() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((91, Status::NeedsAttention));
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    let (usecase, _, sessions) = boundary_usecase(
        vec![boundary_task(91, "ses_dev")],
        vec![],
        sessions,
        state.clone(),
    );

    usecase.run(&plan(Mode::Live, 0)).await.unwrap();
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "CUP полон — доставка отложена"
    );
    assert_eq!(
        state.dev_resume("B", 91),
        Some(0),
        "CUP-held сохраняет запись dev_resume"
    );

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "следующий тик доставляет: {prompts:?}");
    assert!(prompts[0].contains("Implementation phase"), "{prompts:?}");
    assert_eq!(state.dev_resume("B", 91), None, "доставка сняла запись");
}

/// Срез D: мёртвая сессия дева — штатный путь потери (респавн со
/// spawn-промптом), запись dev_resume не переживает респавн.
#[tokio::test]
async fn needs_attention_return_dead_dev_session_loses_resume_record() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((92, Status::NeedsAttention));
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_dev".into());
    let (usecase, _, sessions) = boundary_usecase(
        vec![boundary_task(92, "ses_dev")],
        vec![],
        sessions,
        state.clone(),
    );

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(
        state.dev_resume("B", 92),
        None,
        "респавн снял запись dev_resume"
    );
    assert!(
        !sessions.spawned.lock().unwrap().is_empty(),
        "новая сессия заспавнена штатным путём"
    );
    assert!(sessions.compacted.lock().unwrap().is_empty());
}

/// Common-1 раунда ревью (#2271): запасные пути dev_resume запинены, как у
/// границы. Сцена отказа шага: attempts растёт, запись держится, поста нет.
#[tokio::test]
async fn resume_step_failure_increments_attempts_and_holds_record() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((93, Status::InProgress));
    state.set_dev_resume("B", 93, Some(0));
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    sessions.prompt_fails = true;
    let (usecase, board, sessions) = boundary_usecase(
        vec![boundary_task(93, "ses_dev")],
        vec![],
        sessions,
        state.clone(),
    );

    let _ = usecase.run(&plan(Mode::Live, 7)).await;

    assert_eq!(
        state.dev_resume("B", 93),
        Some(1),
        "отказ шага инкрементит attempts, запись открыта на ретрай"
    );
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("comment#93=")),
        "запасного поста до предела нет"
    );
    assert!(sessions.compacted.lock().unwrap().is_empty());
}

/// Common-1: на пределе попыток доставка уходит в запасной пост с хвостом,
/// запись снимается (геометрия give_up границы).
#[tokio::test]
async fn resume_give_up_at_limit_posts_fallback_and_clears_record() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((94, Status::InProgress));
    state.set_dev_resume("B", 94, Some(2));
    state.set_last_comment_id_for("B", 94, Slot::Dev, "ses_dev", "old");
    let comments = vec![
        CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "old".into(),
            created_ms: 1000,
            database_id: None,
            body: "старое".into(),
        },
        CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "owner".into(),
            created_ms: 3000,
            database_id: None,
            body: "ответ владельца: делай дальше".into(),
        },
    ];
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    sessions.prompt_fails = true;
    let (usecase, board, _sessions) = boundary_usecase(
        vec![boundary_task(94, "ses_dev")],
        comments,
        sessions,
        state.clone(),
    );

    let _ = usecase.run(&plan(Mode::Live, 7)).await;

    let log = board.log.lock().unwrap();
    let post = log
        .iter()
        .find(|line| line.starts_with("comment#94="))
        .expect("запасной пост опубликован");
    assert!(post.contains("Implementation phase"), "пост: {post}");
    assert!(
        post.contains("ответ владельца: делай дальше"),
        "пост несёт хвост после seen: {post}"
    );
    assert_eq!(state.dev_resume("B", 94), None, "запись снята после поста");
}

/// Common-1: отказ запасного поста держит запись на пределе — следующий
/// тик повторит только пост, доставка не теряется молча.
#[tokio::test]
async fn resume_give_up_post_failure_holds_record_at_limit() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((95, Status::InProgress));
    state.set_dev_resume("B", 95, Some(2));
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    sessions.prompt_fails = true;
    let (usecase, board, _sessions) = boundary_usecase(
        vec![boundary_task(95, "ses_dev")],
        vec![],
        sessions,
        state.clone(),
    );
    board
        .comment_fails
        .store(true, std::sync::atomic::Ordering::Relaxed);

    let _ = usecase.run(&plan(Mode::Live, 7)).await;

    assert_eq!(
        state.dev_resume("B", 95),
        Some(3),
        "отказ поста удерживает запись на DELIVERY_LIMIT"
    );
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("comment#95=")),
        "пост не опубликован"
    );
}

/// Common-1: отказ чтения хвоста держит запись на пределе без сброса;
/// после восстановления чтения следующий тик уходит в запасной пост.
#[tokio::test]
async fn resume_tail_failure_holds_at_limit_then_posts() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((96, Status::InProgress));
    state.set_dev_resume("B", 96, Some(0));
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    let (usecase, board, sessions) = boundary_usecase(
        vec![boundary_task(96, "ses_dev")],
        vec![],
        sessions,
        state.clone(),
    );
    board
        .comments_fails
        .store(true, std::sync::atomic::Ordering::Relaxed);

    let _ = usecase.run(&plan(Mode::Live, 7)).await;
    assert_eq!(
        state.dev_resume("B", 96),
        Some(3),
        "отказ хвоста поднимает запись на предел, не сбрасывает её"
    );
    assert!(sessions.prompts.lock().unwrap().is_empty());

    board
        .comments_fails
        .store(false, std::sync::atomic::Ordering::Relaxed);
    let _ = usecase.run(&plan(Mode::Live, 7)).await;
    assert_eq!(
        state.dev_resume("B", 96),
        None,
        "следующий тик: запасной пост снял запись"
    );
    assert!(
        board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("comment#96=") && l.contains("Implementation phase")),
        "запасной пост опубликован"
    );
}

#[tokio::test]
async fn approve_from_test_review_round_does_not_compact() {
    assert_no_boundary_compaction(
        101,
        Status::ReviewTesting,
        true,
        "approve после ревью тестов не компактит",
    )
    .await;
}

#[tokio::test]
async fn approve_from_testing_round_does_not_compact() {
    assert_no_boundary_compaction(
        102,
        Status::Testing,
        true,
        "approve после тестирования не компактит",
    )
    .await;
}

#[tokio::test]
async fn result_review_approve_after_pause_does_not_compact_dev() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((86, Status::NeedsAttention));
    state.set_review_verdict("B", 86, Some(uwuwu_domain::ReviewVerdict::Approve));
    let mut task = boundary_task(86, "ses_dev");
    let mut fields = TaskFields::default();
    fields.set_session(
        Slot::ResultReview,
        uwuwu_domain::SessionRef::parse("ses_result").unwrap(),
    );
    fields.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev").unwrap(),
    );
    fields.set_session(
        Slot::PlanReview,
        uwuwu_domain::SessionRef::parse("ses_plan").unwrap(),
    );
    task.apply_fields(fields);
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    sessions.activity_ms = Some(5000);
    let comments = vec![CommentRef {
        actor_kind: String::new(),
        actor_ref: None,
        channel: crate::ports::CommentChannel::System,
        id: "verdict".into(),
        created_ms: 3000,
        database_id: None,
        body: "approve: код ок".into(),
    }];
    let (usecase, _, sessions) = boundary_usecase(vec![task], comments, sessions, state);

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "Low-only approve результат-ревью не компактит историю реализации"
    );
}

#[tokio::test]
async fn needs_attention_transition_drops_boundary_record() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((84, Status::InProgress));
    state.set_dev_boundary("B", 84, Some((1, true)));
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    let mut dropped = Task::new(84, "t84".into(), Status::NeedsAttention);
    let mut fields = TaskFields::default();
    fields.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_drop").unwrap(),
    );
    dropped.apply_fields(fields);
    let (usecase, _, _) = boundary_usecase(vec![dropped], Vec::default(), sessions, state.clone());

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(state.dev_boundary("B", 84), None);
}

#[tokio::test]
async fn no_comment_boundary_prompt_does_not_claim_approval() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((85, Status::ReviewPlan));
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    let (usecase, _, sessions) = boundary_usecase(
        vec![boundary_task(85, "ses_neutral")],
        Vec::default(),
        sessions,
        state,
    );

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1);
    assert!(
        prompts[0].contains("Implementation phase") && !prompts[0].contains("approved"),
        "переход без approve не утверждает одобрение: {prompts:?}"
    );
}

#[tokio::test]
async fn foreign_reentry_marker_does_not_compact_dev_session() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((74, Status::InProgress));
    state.set_round_reentry_pending("B", 74);
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    let (usecase, _, sessions) = boundary_usecase(
        vec![boundary_task(74, "ses_foreign")],
        Vec::default(),
        sessions,
        state,
    );

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "чужой маркер тестера не компактит дева"
    );
}

fn pause_task(number: u64, session: &str, reviewer: Slot, reviewer_session: &str) -> Task {
    let mut task = boundary_task(number, session);
    let mut fields = TaskFields::default();
    fields.set_session(Slot::Dev, uwuwu_domain::SessionRef::parse(session).unwrap());
    fields.set_session(
        reviewer,
        uwuwu_domain::SessionRef::parse(reviewer_session).unwrap(),
    );
    task.apply_fields(fields);
    task
}

#[tokio::test]
async fn unreadable_reviewer_probe_does_not_compact_dev() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((90, Status::NeedsAttention));
    state.set_review_verdict("B", 90, Some(uwuwu_domain::ReviewVerdict::Approve));
    let mut task = boundary_task(90, "ses_dev");
    let mut fields = TaskFields::default();
    fields.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev").unwrap(),
    );
    fields.set_session(
        Slot::ResultReview,
        uwuwu_domain::SessionRef::parse("ses_result").unwrap(),
    );
    fields.set_session(
        Slot::PlanReview,
        uwuwu_domain::SessionRef::parse("ses_plan").unwrap(),
    );
    task.apply_fields(fields);
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    sessions.activity_ms = Some(5000);
    // Активность план-ревьювера позже вердикта (прод-порядок): без
    // fail-closed пробы результат-ревью детектор принял бы approve как план.
    sessions
        .activity_fails_sessions
        .lock()
        .unwrap()
        .push("ses_result".into());
    let comments = vec![CommentRef {
        actor_kind: String::new(),
        actor_ref: None,
        channel: crate::ports::CommentChannel::System,
        id: "verdict".into(),
        created_ms: 3000,
        database_id: None,
        body: "approve: код ок".into(),
    }];
    let (usecase, _, sessions) = boundary_usecase(vec![task], comments, sessions, state);

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "недостоверная проба ревьювера не даёт хода компакции"
    );
}

#[tokio::test]
async fn pause_without_comments_does_not_compact_dev() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((91, Status::NeedsAttention));
    state.set_review_verdict("B", 91, Some(uwuwu_domain::ReviewVerdict::Approve));
    let task = pause_task(91, "ses_dev", Slot::PlanReview, "ses_plan");
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    sessions.activity_ms = Some(5000);
    let (usecase, _, sessions) = boundary_usecase(vec![task], Vec::default(), sessions, state);

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "без коммента стадия вердикта не подтверждена"
    );
}

#[tokio::test]
async fn stale_plan_reviewer_does_not_compact_dev() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((92, Status::NeedsAttention));
    state.set_review_verdict("B", 92, Some(uwuwu_domain::ReviewVerdict::Approve));
    let task = pause_task(92, "ses_dev", Slot::PlanReview, "ses_plan");
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    sessions.activity_ms = Some(1000);
    let comments = vec![CommentRef {
        actor_kind: String::new(),
        actor_ref: None,
        channel: crate::ports::CommentChannel::System,
        id: "verdict".into(),
        created_ms: 3000,
        database_id: None,
        body: "approve: план ок".into(),
    }];
    let (usecase, _, sessions) = boundary_usecase(vec![task], comments, sessions, state);

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "устаревшая сессия план-ревьювера — активность раньше вердикта"
    );
}

#[tokio::test]
async fn tail_read_failure_keeps_record_at_limit_and_posts_next_tick() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((93, Status::InProgress));
    state.set_dev_boundary("B", 93, Some((2, true)));
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    let comments = vec![CommentRef {
        actor_kind: String::new(),
        actor_ref: None,
        channel: crate::ports::CommentChannel::System,
        id: "verdict".into(),
        created_ms: 3000,
        database_id: None,
        body: "approve: план ок".into(),
    }];
    let (mut usecase, board, sessions) = boundary_usecase(
        vec![boundary_task(93, "ses_tail")],
        comments,
        sessions,
        state.clone(),
    );
    board.comments_fails.store(true, Ordering::Relaxed);

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(
        state.dev_boundary("B", 93),
        Some((3, true)),
        "отказ чтения хвоста держит предел"
    );
    assert!(board.log.lock().unwrap().is_empty());
    assert!(sessions.compacted.lock().unwrap().is_empty());

    board.comments_fails.store(false, Ordering::Relaxed);
    usecase.clock = Arc::new(QuietClock);
    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    let posts = board
        .log
        .lock()
        .unwrap()
        .iter()
        .filter(|line| line.starts_with("comment#93="))
        .count();
    assert_eq!(posts, 1, "следующий тик публикует только пост");
    assert!(verdict_body(&board.log.lock().unwrap()[0]));
    assert_eq!(state.dev_boundary("B", 93), None);
}

#[tokio::test]
async fn admitted_give_up_post_carries_verdict_and_plan_reference() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((94, Status::InProgress));
    state.set_dev_boundary("B", 94, Some((3, true)));
    let comments = vec![CommentRef {
        actor_kind: String::new(),
        actor_ref: None,
        channel: crate::ports::CommentChannel::System,
        id: "verdict".into(),
        created_ms: 3000,
        database_id: None,
        body: "approve: план ок".into(),
    }];
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    let (usecase, board, sessions) = boundary_usecase(
        vec![boundary_task(94, "ses_post_verdict")],
        comments,
        sessions,
        state.clone(),
    );

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    let log = board.log.lock().unwrap();
    let post = log
        .iter()
        .find(|line| line.starts_with("comment#94="))
        .expect("пост после адмиссии опубликован");
    assert!(verdict_body(post), "вердикт перенесён в пост: {post}");
    assert!(
        post.contains("plan is in the task body"),
        "пост указывает на план: {post}"
    );
    assert_eq!(state.dev_boundary("B", 94), None);
    drop(log);
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(
        prompts.len(),
        1,
        "gave_up вернул внутренний None — вердикт доезжает в том же вызове: {prompts:?}"
    );
    assert!(
        verdict_body(&prompts[0]) && wakeup_body(&prompts[0], 94),
        "промпт формы обычного wakeup доставляет текст вердикта: {prompts:?}"
    );
}

#[tokio::test]
async fn give_up_without_verdict_posts_plain_implementation_phase() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((95, Status::InProgress));
    state.set_dev_boundary("B", 95, Some((3, false)));
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    let (usecase, board, _) = boundary_usecase(
        vec![boundary_task(95, "ses_no_verdict")],
        Vec::default(),
        sessions,
        state.clone(),
    );

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    let log = board.log.lock().unwrap();
    let post = log
        .iter()
        .find(|line| line.starts_with("comment#95="))
        .expect("пост без вердикта опубликован");
    assert!(
        post.contains("Implementation phase") && !verdict_body(post),
        "пост без вердикта: {post}"
    );
}

#[tokio::test]
async fn agent_pin_failure_keeps_record_and_sends_no_prompt() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((96, Status::ReviewPlan));
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    sessions.agent_pin_fails.store(true, Ordering::SeqCst);
    let comments = vec![CommentRef {
        actor_kind: String::new(),
        actor_ref: None,
        channel: crate::ports::CommentChannel::System,
        id: "verdict".into(),
        created_ms: 3000,
        database_id: None,
        body: "approve: план ок".into(),
    }];
    let (usecase, _, sessions) = boundary_usecase(
        vec![boundary_task(96, "ses_pin")],
        comments,
        sessions,
        state.clone(),
    );

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(
        sessions.compacted.lock().unwrap().as_slice(),
        ["ses_pin"],
        "компакция admission до пина агента"
    );
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "промпт не идёт при отказе пина"
    );
    assert_eq!(
        state.dev_boundary("B", 96),
        Some((1, true)),
        "запись держится для ретрая"
    );
}

#[tokio::test]
async fn running_compaction_blocks_second_admission() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((97, Status::ReviewPlan));
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    sessions.compaction_ms.lock().unwrap().replace(1000);
    let comments = vec![CommentRef {
        actor_kind: String::new(),
        actor_ref: None,
        channel: crate::ports::CommentChannel::System,
        id: "verdict".into(),
        created_ms: 3000,
        database_id: None,
        body: "approve: план ок".into(),
    }];
    let (usecase, _, sessions) = boundary_usecase(
        vec![boundary_task(97, "ses_running")],
        comments,
        sessions,
        state.clone(),
    );

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "идущая компакция не допускает второй заявки"
    );
    assert_eq!(
        state.dev_boundary("B", 97),
        Some((0, false)),
        "запись ждёт завершения компакции"
    );
}

#[tokio::test]
async fn busy_session_waits_for_idle_before_boundary() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((98, Status::ReviewPlan));
    let sessions = FakeSessions::new();
    let (usecase, _, sessions) = boundary_usecase(
        vec![boundary_task(98, "ses_busy")],
        Vec::default(),
        sessions,
        state.clone(),
    );

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "занятая сессия не компактится"
    );
    assert_eq!(
        state.dev_boundary("B", 98),
        Some((0, false)),
        "запись ждёт idle-сессии"
    );
}

#[tokio::test]
async fn boundary_prompt_advances_seen_cursor() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((99, Status::ReviewPlan));
    state.set_last_comment_id_for("B", 99, Slot::Dev, "ses_seen", "old");
    let comments = vec![
        CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "old".into(),
            created_ms: 1000,
            database_id: None,
            body: "старое".into(),
        },
        CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "verdict".into(),
            created_ms: 3000,
            database_id: None,
            body: "approve: план ок".into(),
        },
    ];
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    let (usecase, _, _) = boundary_usecase(
        vec![boundary_task(99, "ses_seen")],
        comments,
        sessions,
        state.clone(),
    );

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(
        state
            .last_comment_id_for("B", 99, Slot::Dev, "ses_seen")
            .as_deref(),
        Some("verdict"),
        "seen сдвинут после доставки промпта"
    );
}

#[tokio::test]
async fn boundary_prompt_carries_whole_tail_after_dev_seen() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((103, Status::ReviewPlan));
    state.set_last_comment_id_for("B", 103, Slot::Dev, "ses_tail_all", "old");
    let comments = vec![
        CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "old".into(),
            created_ms: 1000,
            database_id: None,
            body: "старое".into(),
        },
        CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "first".into(),
            created_ms: 2000,
            database_id: None,
            body: "первый коммент после seen".into(),
        },
        CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "second".into(),
            created_ms: 3000,
            database_id: None,
            body: "второй коммент после seen".into(),
        },
    ];
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    let (usecase, _, sessions) = boundary_usecase(
        vec![boundary_task(103, "ses_tail_all")],
        comments,
        sessions,
        state.clone(),
    );

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1);
    assert!(
        prompts[0].contains("первый коммент после seen")
            && prompts[0].contains("второй коммент после seen"),
        "промпт несёт весь хвост после seen: {prompts:?}"
    );
    assert!(
        !prompts[0].contains("старое"),
        "уже доставленный коммент не повторяется"
    );
    assert!(
        !wakeup_body(&prompts[0], 103),
        "это промпт границы, а не обычный wakeup с тем же хвостом"
    );
    assert_eq!(
        sessions.compacted.lock().unwrap().as_slice(),
        ["ses_tail_all"],
        "ровно одна компакция сессии границы"
    );
    assert_eq!(
        state
            .last_comment_id_for("B", 103, Slot::Dev, "ses_tail_all")
            .as_deref(),
        Some("second"),
        "курсор пары Dev+сессия сдвинут на последний коммент хвоста"
    );
}

#[tokio::test]
async fn second_tick_does_not_recompact_same_transition() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((100, Status::ReviewPlan));
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    let task = boundary_task(100, "ses_cycle");
    let (usecase, _, sessions) =
        boundary_usecase(vec![task.clone()], Vec::default(), sessions, state.clone());

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();
    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(
        sessions.compacted.lock().unwrap().as_slice(),
        ["ses_cycle"],
        "один переход — одна компакция"
    );
    assert_eq!(sessions.prompts.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn boundary_delivery_held_in_peak() {
    // Пик-гейт общего wakeup-пути стоит до ветки границы (#1993): дев
    // не компактится и не получает промпт, запись остаётся открытой.
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((86, Status::ReviewPlan));
    let (usecase, _, sessions, _) = fixture_usecase_with_models(
        vec![boundary_task(86, "ses_peak")],
        Vec::default(),
        state.clone(),
        Arc::new(PeakClock),
        FakeSessions::new(),
        glm_models(),
    );

    let out = usecase.run(&peak_plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.wakeups_deferred, 1, "пик отложил доставку");
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "в пике компакции нет"
    );
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "в пике промпта нет"
    );
    assert_eq!(
        state.dev_boundary("B", 86),
        Some((0, false)),
        "запись границы осталась открытой"
    );
}

#[tokio::test]
async fn second_plan_approve_recompacts_dev_after_record_clear() {
    // Кейс повторного approve из таблицы плана. В фейке строка не меняет
    // статус: prev переписан руками на ReviewPlan после первой доставки.
    // Пин проверяет, что снятие записи не блокирует вторую компакцию.
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((72, Status::ReviewPlan));
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    let (usecase, _, sessions) = boundary_usecase(
        vec![boundary_task(72, "ses_cycle2")],
        Vec::default(),
        sessions,
        state.clone(),
    );

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    state.set_last_seen_status("B", 72, Status::ReviewPlan);
    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(
        sessions.compacted.lock().unwrap().as_slice(),
        ["ses_cycle2", "ses_cycle2"],
        "каждый цикл плана компактит дев-сессию ровно один раз"
    );
    assert_eq!(
        sessions.prompts.lock().unwrap().len(),
        2,
        "каждый цикл доставляет промпт реализации"
    );
    assert_eq!(
        state.dev_boundary("B", 72),
        None,
        "второй цикл тоже снял запись границы"
    );
}

/// #2687 (ревью результата, раунд 2, Low-2): граничная доставка шагов дева
/// (`dev_steps`) на строке с fail-состоянием несёт указатель среза спавна.
#[tokio::test]
async fn boundary_delivery_after_tester_fail_carries_verdict_pointer() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((93, Status::ReviewPlan));
    state.set_tester_fail_state("B", 93, Some(("head93".into(), 0)));
    state.set_last_comment_id_for("B", 93, Slot::Dev, "ses_boundary93", "old");
    state.mark_own_comment("verdict93", 3000);
    let comments = vec![
        CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "old".into(),
            created_ms: 1000,
            database_id: None,
            body: "старое".into(),
        },
        CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "verdict93".into(),
            created_ms: 3000,
            database_id: None,
            body: "approve: план ок".into(),
        },
    ];
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    let (usecase, _, sessions) = boundary_usecase(
        vec![boundary_task(93, "ses_boundary93")],
        comments,
        sessions,
        state.clone(),
    );

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "один промпт в ту же сессию: {prompts:?}");
    assert!(
        prompts[0].contains("Tester-fail cycle"),
        "указатель среза спавна в граничной доставке: {prompts:?}"
    );
    assert!(
        verdict_body(&prompts[0]),
        "текст вердикта доставлен с промптом: {prompts:?}"
    );
}

/// #2687 (ревью результата, раунд 2, Low-2): доставка возврата из паузы
/// (`dev_boundary`) на строке с fail-состоянием несёт указатель среза спавна.
#[tokio::test]
async fn dev_resume_after_tester_fail_carries_verdict_pointer() {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((94, Status::NeedsAttention));
    state.set_tester_fail_state("B", 94, Some(("head94".into(), 0)));
    state.set_last_comment_id_for("B", 94, Slot::Dev, "ses_dev94", "old");
    let comments = vec![
        CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "old".into(),
            created_ms: 1000,
            database_id: None,
            body: "старое".into(),
        },
        CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "owner94".into(),
            created_ms: 3000,
            database_id: None,
            body: "ответ владельца: делай дальше".into(),
        },
    ];
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    let (usecase, _, sessions) = boundary_usecase(
        vec![boundary_task(94, "ses_dev94")],
        comments,
        sessions,
        state.clone(),
    );

    usecase.run(&plan(Mode::Live, 7)).await.unwrap();

    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "один промпт доставки: {prompts:?}");
    assert!(
        prompts[0].contains("Tester-fail cycle"),
        "указатель среза спавна в доставке возврата: {prompts:?}"
    );
    assert!(
        prompts[0].contains("ответ владельца: делай дальше"),
        "текст ответа владельца в хвосте: {prompts:?}"
    );
}
