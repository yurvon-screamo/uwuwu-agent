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
        CommentRef {actor_kind: String::new(), actor_ref: None, channel: crate::ports::CommentChannel::System,
            id: "c_q".into(),
            database_id: None,
            created_ms: 10,
            body: "**Вопрос q-1 к роли author** (спрашивающий: ses_asker)\n\nЧто с грамматикой?\n\n_Ответ: task_answer(...)_".into(),
        },
        CommentRef {actor_kind: String::new(), actor_ref: None, channel: crate::ports::CommentChannel::System,
            id: "c_a".into(),
            database_id: None,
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
    fixture_at(rows, 7, record, clock)
}

/// Фикстура с вопросом на заданной строке — сценарии «вопрос про чужую
/// строку» (#2007): строка пинга и строка вопроса различаются.
fn fixture_at(
    rows: Vec<Task>,
    number: u64,
    record: QuestionRecord,
    clock: Arc<dyn Clock>,
) -> (TickUseCase, Arc<FakeSessions>, Arc<MemState>) {
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .questions
        .push(("B".into(), number, record));
    let board = Arc::new(FakeBoard {
        rows: Mutex::new(rows),
        log: Mutex::default(),
        comments: comments(),
        fields_fails: AtomicBool::new(false),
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
        head_sha: Mutex::default(),
        probe_fails: AtomicBool::new(false),
    });
    let u = TickUseCase {
        board,
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        prs,
        clock,
        state: state.clone(),
        ..base_usecase()
    };
    (u, sessions, state)
}

fn ticket(n: u64, status: Status) -> Task {
    task(n, status)
}

/// Вариант фикстуры с явной пик-картой и пик-часами (#2206, #2225):
/// обратная нога вопроса гейтится по модели слота спрашивающего —
/// review-слот на пиковом провайдере, Dev вне пика (канон-карта).
fn peak_fixture(
    rows: Vec<Task>,
    record: QuestionRecord,
) -> (TickUseCase, Arc<FakeSessions>, Arc<MemState>) {
    let (mut u, sessions, state) = fixture(rows, record, Arc::new(PeakClock));
    u.models = explicit_peak_models();
    (u, sessions, state)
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
    // #2682: образец ответа в промпте несёт session адресата литералом.
    assert!(
        prompts[0].contains("session: \"ses_tester\""),
        "образец task_answer несёт session цели: {}",
        prompts[0]
    );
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
    // #2682: образец fresh-read ответа несёт session спрашивающего.
    assert!(
        prompts[0].contains("session: \"ses_asker\""),
        "образец fresh-read несёт session спрашивающего: {}",
        prompts[0]
    );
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
            slots: vec![Slot::Dev],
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

/// #2206: ответ спрашивающему — тоже запуск хода; ревьюер-спрашивающий
/// на GLM получает его только после конца окна, запись остаётся открытой.
#[tokio::test]
async fn answer_leg_defers_in_peak_for_glm_asker_2206() {
    let mut record = question("q-1", "author", Some("ses_author"), "ses_asker", 100);
    // Канон доски, какой пишет прод (status_name): «ReviewPlan» парсится
    // в Empty → Dev-фолбэк, и гейт мерил не тот слот (#2225).
    record.round_status = "Plan review".into();
    record.set_state(uwuwu_domain::QuestionState::Answered {
        comment_id: "c_a".into(),
        by: uwuwu_domain::AnswerBy::Role,
        at: 150,
    });
    let mut t = ticket(7, Status::ReviewPlan);
    t.set_priority(uwuwu_domain::Priority::High);
    let (u, sessions, state) = peak_fixture(vec![t], record);
    let mut out = TickOutcome::default();
    let mut active = 0usize;
    u.question_pass(
        &peak_plan(Mode::Live, 7),
        &HashMap::new(),
        &mut active,
        &mut out,
    )
    .await;

    assert_eq!(out.answers_delivered, 0);
    assert_eq!(out.answers_deferred, 1, "ответ отложен окном");
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "ход в пике не запущен"
    );
    assert!(
        !state.questions("B", 7)[0].answer_notified,
        "запись не закрыта — донесём после окна"
    );
}

/// #2225, негатив: High + Dev в пике — ответ доставлен (Dev-модель вне
/// пика у канон-карты, а high-bypass у Dev есть). Пин на отсутствие
/// избыточного гейта: мутация снятия bypass краснит review-кейс выше,
/// этот обязан остаться зелёным.
#[tokio::test]
async fn answer_leg_delivers_in_peak_for_high_dev_asker_2225() {
    let mut record = question("q-1", "author", Some("ses_author"), "ses_asker", 100);
    record.round_status = "In Progress".into();
    record.set_state(uwuwu_domain::QuestionState::Answered {
        comment_id: "c_a".into(),
        by: uwuwu_domain::AnswerBy::Role,
        at: 150,
    });
    let mut t = ticket(7, Status::InProgress);
    t.set_priority(uwuwu_domain::Priority::High);
    let (u, sessions, state) = peak_fixture(vec![t], record);
    let mut out = TickOutcome::default();
    let mut active = 0usize;
    u.question_pass(
        &peak_plan(Mode::Live, 7),
        &HashMap::new(),
        &mut active,
        &mut out,
    )
    .await;

    assert_eq!(
        out.answers_delivered, 1,
        "ответ Dev-спрашивающему доставлен"
    );
    assert_eq!(out.answers_deferred, 0, "пик-обход Dev не держит");
    assert_eq!(sessions.prompts.lock().unwrap().len(), 1, "ход запущен");
    assert!(
        state.questions("B", 7)[0].answer_notified,
        "запись закрыта доставкой"
    );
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
    // #2682: образец fresh-read ответа несёт session спрашивающего.
    assert!(
        prompts[0].contains("session: \"ses_asker\""),
        "образец fresh-read несёт session спрашивающего: {}",
        prompts[0]
    );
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

#[tokio::test]
async fn delivery_uses_live_inputs_and_marks_the_stale_ones() {
    let mut t = with_test_session(ticket(7, Status::Testing), "ses_tester");
    // Строку поднял владелец: доставка идёт по живым входам, не по
    // замороженным в записи (шаг 2 «Доставки», #2007).
    t.set_complexity(uwuwu_domain::Complexity::High);
    let mut record = question("q-1", "tester", Some("ses_tester"), "ses_asker", 100);
    record.complexity = "low".into();
    let (u, sessions, state) = fixture(vec![t], record, Arc::new(FixedClock));
    let mut out = TickOutcome::default();
    let mut active = 0usize;
    u.question_pass(&plan(Mode::Live, 7), &HashMap::new(), &mut active, &mut out)
        .await;
    assert_eq!(out.questions_delivered, 1);
    assert_eq!(out.questions_inputs_stale, 1, "дрейф входов посчитан");
    let stored = state.questions("B", 7);
    assert_eq!(stored[0].complexity, "high", "запись получает живые входы");
    assert_eq!(sessions.prompts.lock().unwrap().len(), 1);
}

#[test]
fn addressed_comments_do_not_become_round_material_or_dev_boundary() {
    let comments = vec![
        CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "c_old".into(),
            database_id: None,
            created_ms: 10,
            body: "старый".into(),
        },
        CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "c_verdict".into(),
            database_id: None,
            created_ms: 40,
            body: "вердикт".into(),
        },
        CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "c_q".into(),
            database_id: None,
            created_ms: 90,
            body: "**Вопрос q-1 к роли tester**".into(),
        },
    ];
    let addressed = |id: &str| id == "c_q";
    let fresh = crate::pipeline::actions::fresh_round_comments(&comments, Some(20), &addressed);
    assert_eq!(
        fresh.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        vec!["c_verdict"],
        "свежесть отсекает старое, адресованное — нет в промпте"
    );
    assert!(
        crate::pipeline::actions::fresh_round_comments(&comments, None, &addressed).is_empty(),
        "без пробы активности материала раунда нет"
    );
    assert_eq!(
        crate::pipeline::dev_gate::verdict_ms_ignoring_addressed(&comments, &addressed),
        Some(40),
        "Q&A-коммент не сдвигает границу дева"
    );
}

#[tokio::test]
async fn a_question_about_a_foreign_row_still_suppresses_the_asker_ping() {
    // Сценарий инцидента (US-1): держатель строки 7 спросил роль строки 8.
    // Ожидание ответа — не тишина его собственной строки: пинг подавлен,
    // строка не уезжает в Needs attention (широту держит TTL).
    let mut t = ticket(7, Status::Testing);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Test,
        uwuwu_domain::SessionRef::parse("ses_tester").unwrap(),
    );
    t.apply_fields(f);
    let (u, _sessions, _state) = fixture_at(
        vec![t.clone()],
        8,
        question("q-8", "author", Some("ses_dev"), "ses_tester", 100),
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
}

#[test]
fn delivery_never_overwrites_an_answer_that_arrived_first() {
    // Ответ роли, пришедший, пока шёл промпт доставки: запись остаётся
    // Answered, доставка только фиксирует слот и живые входы.
    let mut record = question("q-1", "tester", Some("ses_tester"), "ses_asker", 100);
    record.set_state(uwuwu_domain::QuestionState::Answered {
        comment_id: "c_a".into(),
        by: uwuwu_domain::AnswerBy::Role,
        at: 150,
    });
    crate::pipeline::questions::apply_delivery(&mut record, 200, true, "high", "high");
    assert!(matches!(record.state, QuestionStateWire::Answered { .. }));
    assert!(record.target_was_holder);
    assert_eq!(record.complexity, "high");

    // Обычный путь: Queued → Delivered.
    let mut queued = question("q-2", "tester", Some("ses_tester"), "ses_asker", 100);
    crate::pipeline::questions::apply_delivery(&mut queued, 200, false, "regular", "medium");
    assert!(matches!(queued.state, QuestionStateWire::Delivered { .. }));
}

#[test]
fn late_answer_is_not_marked_as_delivered() {
    let delivered = QuestionStateWire::Unanswered {
        reason: crate::tasks::questions::UnansweredReasonWire::Silent {
            target: "ses_tester".into(),
        },
        at: 200,
    };
    let mut fresh = question("q-1", "tester", Some("ses_tester"), "ses_asker", 100);
    // Роль ответила после исхода: состояние уехало — отметка не ставится,
    // следующий тик донесёт настоящий ответ.
    fresh.set_state(uwuwu_domain::QuestionState::Answered {
        comment_id: "c_a".into(),
        by: uwuwu_domain::AnswerBy::Role,
        at: 250,
    });
    crate::pipeline::questions::mark_answer_delivered(&mut fresh, &delivered);
    assert!(!fresh.answer_notified);

    // Состояние не уехало — отметка ставится.
    let mut same = question("q-2", "tester", Some("ses_tester"), "ses_asker", 100);
    same.set_state(uwuwu_domain::QuestionState::Delivered {
        target: "ses_tester".into(),
        at: 200,
    });
    let snapshot = same.state.clone();
    crate::pipeline::questions::mark_answer_delivered(&mut same, &snapshot);
    assert!(same.answer_notified);
}

#[tokio::test]
async fn run_puts_a_waiting_holder_into_the_order_rule() {
    // Связка боевого пути: run → stage_holders → question_pass. Открытый
    // раунд-маркер строки держит вопрос до стадийной доставки.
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
    state.set_round_reentry_pending("B", 7);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.questions_order_deferred, 1, "вход стадии идёт первым");
    assert!(
        sessions
            .prompts
            .lock()
            .unwrap()
            .iter()
            .all(|p| !p.contains(QUESTION_PROMPT_MARKER)),
        "вопрос не доставлен мимо входа"
    );
}

#[tokio::test]
async fn a_round_marker_on_a_dev_row_is_foreign_and_does_not_defer() {
    // Раунд-маркер ставится Test/ревью-слотам: на Dev-строке он чужой и
    // вопрос роли Dev идёт (Gherkin «анти-цикл и границы»).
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
    state.set_round_reentry_pending("B", 7);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.questions_order_deferred, 0);
    assert_eq!(out.questions_delivered, 1, "чужой маркер вопрос не держит");
    let question_prompts = sessions
        .prompts
        .lock()
        .unwrap()
        .iter()
        .filter(|p| p.contains(QUESTION_PROMPT_MARKER))
        .count();
    assert_eq!(question_prompts, 1, "вопрос доставлен");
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

/// Строка со сессией в ячейке Test.
fn with_test_session(mut t: Task, session: &str) -> Task {
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Test,
        uwuwu_domain::SessionRef::parse(session).unwrap(),
    );
    t.apply_fields(f);
    t
}

#[tokio::test]
async fn stage_holders_merge_rows_and_defer_on_any() {
    let (u, _s, state) = fixture(
        vec![],
        question("q-1", "tester", Some("ses_tester"), "ses_asker", 100),
        Arc::new(FixedClock),
    );
    let bp = board_plan();
    let clean = with_test_session(ticket(7, Status::Testing), "ses_master");
    let moved = with_test_session(ticket(8, Status::Testing), "ses_master");
    let other = with_test_session(ticket(9, Status::Testing), "ses_tester");
    // Переход строки 8 ещё не обработан: её держатель ждёт стадийную доставку.
    state.set_last_seen_status("B", 8, Status::InProgress);
    let rows = vec![(0, 0, &bp, clean), (0, 1, &bp, moved), (0, 2, &bp, other)];
    let holders = u.stage_holders(&rows);
    let master = holders.get("ses_master").expect("мастер-держатель");
    assert_eq!(master.slots, vec![Slot::Test], "слоты не дублируются");
    assert!(
        master.blocked,
        "держатель нескольких строк — дефер по любой"
    );
    assert!(master.holds(Slot::Test));
    let solo = holders.get("ses_tester").expect("держатель чистой строки");
    assert!(!solo.blocked, "маркер чужой строки не протекает");
}

#[tokio::test]
async fn a_pending_transition_of_another_row_does_not_defer_the_question() {
    let (u, sessions, state) = fixture(
        vec![with_test_session(ticket(7, Status::Testing), "ses_tester")],
        question("q-1", "tester", Some("ses_tester"), "ses_asker", 100),
        Arc::new(FixedClock),
    );
    let bp = board_plan();
    let clean = with_test_session(ticket(7, Status::Testing), "ses_tester");
    let moved = with_test_session(ticket(8, Status::Testing), "ses_other");
    state.set_last_seen_status("B", 8, Status::InProgress);
    let rows = vec![(0, 0, &bp, clean), (0, 1, &bp, moved)];
    let holders = u.stage_holders(&rows);
    let mut out = TickOutcome::default();
    let mut active = 0usize;
    u.question_pass(&plan(Mode::Live, 7), &holders, &mut active, &mut out)
        .await;
    assert_eq!(out.questions_delivered, 1, "чужой маркер вопрос не держит");
    assert_eq!(out.questions_order_deferred, 0);
    assert_eq!(sessions.prompts.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn answer_leg_defers_while_the_asker_row_entry_is_open() {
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
    let holders = HashMap::from([(
        "ses_asker".to_string(),
        StageHolder {
            slots: vec![Slot::Dev],
            blocked: true,
        },
    )]);
    let mut out = TickOutcome::default();
    let mut active = 0usize;
    u.question_pass(&plan(Mode::Live, 7), &holders, &mut active, &mut out)
        .await;
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "ответ ждёт входа"
    );
    assert_eq!(out.answers_order_deferred, 1);
    assert_eq!(out.answers_delivered, 0);
    assert!(
        !state.questions("B", 7)[0].answer_notified,
        "отметка доставки не ставится дефером"
    );
}

#[tokio::test]
async fn raw_tail_drops_addressed_comments_but_moves_the_cursor() {
    let board = FakeBoard {
        rows: Mutex::new(vec![]),
        log: Mutex::default(),
        comments: vec![
            CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: "c_seen".into(),
                database_id: None,
                created_ms: 5,
                body: "уже доставлено".into(),
            },
            CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: "c_plain".into(),
                database_id: None,
                created_ms: 10,
                body: "обычный коммент".into(),
            },
            CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: "c_q".into(),
                database_id: None,
                created_ms: 20,
                body: "**Вопрос q-1 к роли tester**".into(),
            },
        ],
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    };
    let state = MemState(Mutex::default());
    state.set_last_comment_id_for("B", 7, Slot::Dev, "ses_dev", "c_seen");
    state.mark_addressed_comment("B", 7, "c_q");
    let tail = crate::pipeline::dev_tail::raw_tail(&board, &state, &board_plan(), 7, "ses_dev")
        .await
        .expect("хвост читается");
    assert_eq!(tail.text, "обычный коммент", "Q&A-коммент в промпт не едет");
    assert_eq!(
        tail.last_id.as_deref(),
        Some("c_q"),
        "курсор двигается за весь хвост — иначе адресованный всплывёт"
    );
}

#[tokio::test]
async fn raw_tail_first_wakeup_delivers_all_after_dev_birth() {
    // #2281/#2320 срез 5, dev-граница: без seen-курсора хвост dev-темы
    // несёт все комменты новее метки спавна слота Dev, а не только
    // последний. Пин на мутанте «dev_tail не передал spawned_at».
    let board = FakeBoard {
        rows: Mutex::new(vec![]),
        log: Mutex::default(),
        comments: vec![
            CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: "c_before".into(),
                database_id: None,
                created_ms: 5,
                body: "до рождения".into(),
            },
            CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: "c_verdict".into(),
                database_id: None,
                created_ms: 20,
                body: "вердикт".into(),
            },
            CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: "c_later".into(),
                database_id: None,
                created_ms: 30,
                body: "поздний коммент".into(),
            },
        ],
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    };
    let state = MemState(Mutex::default());
    state.mark_spawn("B", 7, Slot::Dev, 15);
    let tail = crate::pipeline::dev_tail::raw_tail(&board, &state, &board_plan(), 7, "ses_dev")
        .await
        .expect("хвост читается");
    assert!(
        tail.text.contains("вердикт") && tail.text.contains("поздний коммент"),
        "оба послерожденных коммента в хвосте: {:?}",
        tail.text
    );
    assert!(
        !tail.text.contains("до рождения"),
        "дородовой коммент срезан: {:?}",
        tail.text
    );
    assert_eq!(
        tail.last_id.as_deref(),
        Some("c_later"),
        "курсор встаёт на последний доставленный"
    );
}

#[test]
fn question_live_rows_requires_full_sight() {
    let bp = board_plan();
    let boards = vec![(&bp, vec![ticket(7, Status::Testing)])];
    let live = crate::pipeline::tick::question_live_rows(&boards, &[]).expect("полное зрение");
    assert!(live.contains("B:7"));
    assert!(
        crate::pipeline::tick::question_live_rows(&boards, &["B2".to_string()]).is_none(),
        "отказ доски откладывает prune: иначе снесло бы её открытые вопросы"
    );
}

#[test]
fn pass_gate_needs_the_switch_and_a_live_tick() {
    use crate::pipeline::questions::pass_active;
    assert!(pass_active(true, Mode::Live));
    assert!(
        !pass_active(false, Mode::Live),
        "выключенный механизм молчит"
    );
    assert!(
        !pass_active(true, Mode::Observe),
        "observe-тик промптов не шлёт"
    );
}
