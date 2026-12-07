//! Сцены прохода вопросов агентов (#2007): обе ноги доставки, правило
//! порядка, исходы и подавление пинга.

use super::*;
use crate::pipeline::questions::{StageHolder, QUESTION_PROMPT_MARKER};
use crate::tasks::questions::{QuestionRecord, QuestionStateWire};
use std::collections::HashMap;

fn question(
    qid: &str,
    role: &str,
    target: Option<&str>,
    asker: &str,
    asked_ms: u64,
) -> QuestionRecord {
    QuestionRecord {
        qid: qid.into(),
        role: role.into(),
        comment_id: "c_q".into(),
        asked_ms,
        round_status: "Testing".into(),
        asker_session: asker.into(),
        asker_executor: "default".into(),
        complexity: "regular".into(),
        priority: "medium".into(),
        state: QuestionStateWire::Queued {
            target: target.unwrap_or_default().into(),
        },
        target_was_holder: false,
        answer_notified: false,
        answer_undelivered: false,
    }
}

fn comments() -> Vec<CommentRef> {
    vec![
        CommentRef {
            id: "c_q".into(),
            created_ms: 10,
            body: "**Вопрос q-1 к роли author** (спрашивающий: ses_asker)\n\nЧто с грамматикой?\n\n_Ответ: task_answer(...)_".into(),
        },
        CommentRef {
            id: "c_a".into(),
            created_ms: 150,
            body: "> **Вопрос q-1 к роли author**\n\n**Answer to q-1**\n\nГрамматика покрыта.".into(),
        },
    ]
}

fn fixture(
    rows: Vec<Task>,
    record: QuestionRecord,
    clock: Arc<dyn Clock>,
) -> (TickUseCase, Arc<FakeSessions>, Arc<MemState>) {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .questions
        .push(("B".into(), 7, record));
    let board = Arc::new(FakeBoard {
        rows: Mutex::new(rows),
        log: Mutex::default(),
        comments: comments(),
        fields_fails: false,
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let mut sessions = FakeSessions::new();
    sessions.idle_reply = true;
    let sessions = Arc::new(sessions);
    let prs = Arc::new(FakePrs {
        state: PrState::Missing,
        merges: Mutex::default(),
        merge_fails: AtomicBool::new(false),
        probes: Mutex::default(),
        url: Mutex::default(),
    });
    let u = TickUseCase {
        board,
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        prs,
        clock,
        state: state.clone(),
        models: Arc::new(crate::spawn_models::SpawnModels::canonical()),
        boot_ms: 0,
        quota: None,
    };
    (u, sessions, state)
}

fn ticket(n: u64, status: Status) -> Task {
    task(n, status)
}

#[tokio::test]
async fn question_is_delivered_to_the_role_session() {
    let mut t = ticket(7, Status::Testing);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Test,
        uwuwu_domain::SessionRef::parse("ses_tester").unwrap(),
    );
    t.apply_fields(f);
    let (u, sessions, state) = fixture(
        vec![t],
        question("q-1", "tester", Some("ses_tester"), "ses_asker", 100),
        Arc::new(FixedClock),
    );
    let mut out = TickOutcome::default();
    let mut active = 0usize;
    u.question_pass(&plan(Mode::Live, 7), &HashMap::new(), &mut active, &mut out)
        .await;

    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "один промпт на вопрос");
    assert!(
        prompts[0].contains(QUESTION_PROMPT_MARKER) && prompts[0].contains("to your role tester"),
        "промпт несёт маркер вопроса: {}",
        prompts[0]
    );
    assert!(prompts[0].contains("tools.uwuwu.task_answer("));
    assert!(prompts[0].contains("Что с грамматикой?"));
    assert!(
        !prompts[0].contains("_Ответ:"),
        "инструкция ответа не часть вопроса"
    );
    assert_eq!(out.questions_delivered, 1);
    assert_eq!(active, 1, "доставка заняла слот капа");
    let stored = state.questions("B", 7);
    assert!(matches!(
        stored[0].state,
        QuestionStateWire::Delivered { .. }
    ));
}

#[tokio::test]
async fn dead_target_is_terminal_without_prompt() {
    let (u, sessions, state) = fixture(
        vec![ticket(7, Status::Testing)],
        question("q-1", "tester", Some("ses_gone"), "ses_asker", 100),
        Arc::new(FixedClock),
    );
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_gone".into());
    let mut out = TickOutcome::default();
    let mut active = 0usize;
    u.question_pass(&plan(Mode::Live, 7), &HashMap::new(), &mut active, &mut out)
        .await;
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(
        prompts.len(),
        1,
        "мёртвой цели не пишем, спрашивающему — исход"
    );
    assert!(prompts[0].contains("No answer for q-1"));
    drop(prompts);
    assert_eq!(out.questions_unanswered, 1);
    assert_eq!(active, 1, "исход спрашивающему — ход, слот занят");
    let stored = state.questions("B", 7);
    assert!(matches!(
        stored[0].state,
        QuestionStateWire::Unanswered { .. }
    ));
}

#[tokio::test]
async fn unknown_liveness_defers_and_keeps_queued() {
    let (u, sessions, state) = fixture(
        vec![ticket(7, Status::Testing)],
        question("q-1", "tester", Some("ses_tester"), "ses_asker", 100),
        Arc::new(FixedClock),
    );
    sessions
        .unknown_sessions
        .lock()
        .unwrap()
        .push("ses_tester".into());
    let mut out = TickOutcome::default();
    let mut active = 0usize;
    u.question_pass(&plan(Mode::Live, 7), &HashMap::new(), &mut active, &mut out)
        .await;
    assert!(sessions.prompts.lock().unwrap().is_empty());
    assert_eq!(out.questions_deferred, 1);
    let stored = state.questions("B", 7);
    assert!(matches!(stored[0].state, QuestionStateWire::Queued { .. }));
}

#[tokio::test]
async fn order_rule_defers_question_while_entry_is_open() {
    // Цель — держатель стадии строки, у которой открыта граница дева:
    // сначала стадийная доставка (компакт и промпт), вопрос — следующим тиком.
    let mut t = ticket(7, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev").unwrap(),
    );
    t.apply_fields(f);
    let (u, sessions, state) = fixture(
        vec![t],
        question("q-1", "author", Some("ses_dev"), "ses_asker", 100),
        Arc::new(FixedClock),
    );
    state.set_dev_boundary("B", 7, Some((0, true)));
    let holders = HashMap::from([(
        "ses_dev".to_string(),
        StageHolder {
            slot: Slot::Dev,
            blocked: true,
        },
    )]);
    let mut out = TickOutcome::default();
    let mut active = 0usize;
    u.question_pass(&plan(Mode::Live, 7), &holders, &mut active, &mut out)
        .await;
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "вопрос ждёт входа"
    );
    assert_eq!(out.questions_order_deferred, 1);
    assert!(matches!(
        state.questions("B", 7)[0].state,
        QuestionStateWire::Queued { .. }
    ));
}

#[tokio::test]
async fn answer_is_delivered_to_the_asker() {
    let mut record = question("q-1", "tester", Some("ses_tester"), "ses_asker", 100);
    record.set_state(uwuwu_domain::QuestionState::Answered {
        comment_id: "c_a".into(),
        by: uwuwu_domain::AnswerBy::Role,
        at: 150,
    });
    let (u, sessions, state) = fixture(
        vec![ticket(7, Status::Testing)],
        record,
        Arc::new(FixedClock),
    );
    let mut out = TickOutcome::default();
    let mut active = 0usize;
    u.question_pass(&plan(Mode::Live, 7), &HashMap::new(), &mut active, &mut out)
        .await;
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1);
    assert!(
        prompts[0].contains("Answer to your question q-1"),
        "промпт возврата: {}",
        prompts[0]
    );
    assert_eq!(out.answers_delivered, 1);
    drop(prompts);
    assert!(state.questions("B", 7)[0].answer_notified);
}

#[tokio::test]
async fn dead_asker_is_terminal_and_not_retried() {
    let mut record = question("q-1", "tester", Some("ses_tester"), "ses_asker", 100);
    record.set_state(uwuwu_domain::QuestionState::Answered {
        comment_id: "c_a".into(),
        by: uwuwu_domain::AnswerBy::Role,
        at: 150,
    });
    let (u, sessions, state) = fixture(
        vec![ticket(7, Status::Testing)],
        record,
        Arc::new(FixedClock),
    );
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_asker".into());
    let mut out = TickOutcome::default();
    let mut active = 0usize;
    u.question_pass(&plan(Mode::Live, 7), &HashMap::new(), &mut active, &mut out)
        .await;
    assert!(sessions.prompts.lock().unwrap().is_empty());
    let stored = state.questions("B", 7);
    assert!(stored[0].answer_undelivered, "терминально, ретраев нет");
    // Повторный проход не пытается снова.
    let mut out2 = TickOutcome::default();
    u.question_pass(
        &plan(Mode::Live, 7),
        &HashMap::new(),
        &mut active,
        &mut out2,
    )
    .await;
    assert_eq!(out2.answers_delivered, 0);
}

#[tokio::test]
async fn ttl_marks_silent_and_notifies_the_asker() {
    // now_ms = 7 ч: вопрос доставлен в 0, TTL 6 ч — исход Silent + промпт исхода.
    struct TtlClock;
    impl Clock for TtlClock {
        fn utc_minute(&self) -> UtcMinute {
            UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            7 * 3_600_000
        }
    }
    let mut record = question("q-1", "tester", Some("ses_tester"), "ses_asker", 0);
    record.set_state(uwuwu_domain::QuestionState::Delivered {
        target: "ses_tester".into(),
        at: 10,
        target_was_holder: true,
    });
    let (u, sessions, state) =
        fixture(vec![ticket(7, Status::Testing)], record, Arc::new(TtlClock));
    let mut out = TickOutcome::default();
    let mut active = 0usize;
    u.question_pass(&plan(Mode::Live, 7), &HashMap::new(), &mut active, &mut out)
        .await;
    assert_eq!(out.questions_unanswered, 1);
    let stored = state.questions("B", 7);
    assert!(matches!(
        stored[0].state,
        QuestionStateWire::Unanswered {
            reason: crate::tasks::questions::UnansweredReasonWire::Silent { .. },
            ..
        }
    ));
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("No answer for q-1"));
    assert!(prompts[0].contains("fresh-read"));
    drop(prompts);
    assert!(state.questions("B", 7)[0].answer_notified);
}

#[tokio::test]
async fn asker_waits_until_the_reverse_leg_is_delivered() {
    let mut record = question("q-1", "tester", Some("ses_tester"), "ses_asker", 100);
    record.set_state(uwuwu_domain::QuestionState::Answered {
        comment_id: "c_a".into(),
        by: uwuwu_domain::AnswerBy::Role,
        at: 150,
    });
    let (_, _, state) = fixture(
        vec![ticket(7, Status::Testing)],
        record,
        Arc::new(FixedClock),
    );
    assert!(
        state.asker_awaits("ses_asker"),
        "ответ ещё не доставлен — пинг подавлен"
    );
    assert!(!state.asker_awaits("ses_other"));
}

#[tokio::test]
async fn stall_pass_suppresses_ping_while_a_question_is_open() {
    let mut t = ticket(7, Status::Testing);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Test,
        uwuwu_domain::SessionRef::parse("ses_tester").unwrap(),
    );
    t.apply_fields(f);
    let (u, _sessions, state) = fixture(
        vec![t.clone()],
        question("q-1", "author", Some("ses_dev"), "ses_tester", 100),
        Arc::new(FixedClock),
    );
    let mut out = TickOutcome::default();
    let act = u
        .stall_pass(
            &board_plan(),
            &t,
            crate::pipeline::tick::CupGate {
                policy: plan(Mode::Live, 7).policy,
                active_now: 0,
            },
            &mut out,
        )
        .await
        .unwrap();
    assert_eq!(act, crate::pipeline::stall_gates::StallAct::QuestionPending);
    assert_eq!(out.stall_question_pending, 1);
    assert!(state.asker_awaits("ses_tester"));
}

#[test]
fn prompt_marker_does_not_collide_with_stage_markers() {
    for (_, marker) in crate::pipeline::STAGE_PROMPTS {
        assert!(
            !QUESTION_PROMPT_MARKER.contains(marker) && !marker.contains(QUESTION_PROMPT_MARKER),
            "маркер вопроса пересекается со стадией {marker}"
        );
    }
}
