//! Ревью-раунды: кап, вердикты, стрик-счётчики.

use super::*;

#[tokio::test]
async fn verdict_in_review_window_is_not_consumed_and_wakes_next_holder() {
    // #1533: тик в окне «вердикт опубликован → статус переведён» читает хвост
    // глазами слота ревьюера: own-срез (#1204) признаёт вердикт своим
    // (активность ревьюера новее собственного поста), но seen-курсор через
    // вердикт двигать нельзя — читатель (спавн до коммента) не его адресат,
    // вердикт ждёт следующего держателя. Прод-факт #1526 24.11: тик 10:08:20
    // в 65-секундной паузе съел вердикт (self_echo_sliced foreign=0), держатель
    // получил ложный мягкий сталл-пинг и откатил вердикт.
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_own_comment("verdict", 10, None);
    state.set_last_comment_id_for(
        "Задачи uwuwu",
        61,
        Slot::PlanReview,
        "ses_rev_61",
        "old-seen",
    );

    // ревьюер заспавнен до вердикта (раунд открылся раньше поста);
    // seen-статус пре-сию — тик не считает строку входом в стадию
    // и не снимает PlanReview-сессию по fresh-eyes
    state.mark_spawn("Задачи uwuwu", 61, Slot::PlanReview, 500);
    state.set_last_seen_status("Задачи uwuwu", 61, Status::ReviewPlan);
    let (u, sessions, state) = wake_usecase(
        vec![plan_review_task(61, "ses_rev_61")],
        review_window_comments("plan-reviewer"),
        Some(5000), // ход ревьюера закрылся после поста вердикта
        true,
        state,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 0, "свой вердикт не будит ревьюера");
    let sent1 = sessions.prompts.lock().unwrap().join("\n");
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "фаза 1 без доставок: {sent1}"
    );
    assert_eq!(
        state.last_seen_id().as_deref(),
        Some("old-seen"),
        "seen не двигается через вердикт — он адресован следующему держателю"
    );

    // Перевод статуса (ревьюер вернул строку в работу): вердикт foreign для
    // дев-сессии (её активность старше коммента) — доставляется.
    let (u2, sessions2, state2) = wake_usecase(
        vec![dev_task(61, "ses_dev_61")],
        review_window_comments("plan-reviewer"),
        Some(1000), // активность держателя старше вердикта
        true,
        state,
    );
    let out2 = u2.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out2.wakeups, 1,
        "вердикт доходит до держателя после перевода статуса"
    );
    let sent = sessions2.prompts.lock().unwrap().join("\n");
    assert!(sent.contains("request_changes ревьювера"), "{sent}");

    // seen двигается только фактом доставки
    assert_eq!(state2.last_seen_id().as_deref(), Some("verdict"));
}

/// #2016 + #2682 (финальная форма после family-identity): вердикт в окне
/// «пост → перевод» НЕ возвращается автору wakeup'ом (срез по своей роли
/// в fresh-окне) и не съедает хвост следующего держателя. Курсор
/// принадлежит паре «строка × слот», а не строке: дев получает вердикт.
#[tokio::test]
async fn verdict_delivered_to_author_still_reaches_next_holder() {
    // Arrange — фаза 1: ревьюер ещё в ResultReview, активность старше
    // вердикта (fresh-окно): реестровый член own-среза молчит, режет
    // только тождество роли автора держателю (#2682)
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_own_comment("verdict", 10, None);
    state.set_last_comment_id_for(
        "Задачи uwuwu",
        64,
        Slot::ResultReview,
        "ses_rev_64",
        "old-seen",
    );
    state.set_last_seen_status("Задачи uwuwu", 64, Status::ReviewResult);
    let mut reviewer = task(64, Status::ReviewResult);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::ResultReview,
        uwuwu_domain::SessionRef::parse("ses_rev_64").unwrap(),
    );
    reviewer.apply_fields(f);
    let (u1, sessions1, state) = wake_usecase(
        vec![reviewer],
        review_window_comments("code-quality-reviewer"),
        Some(2000),
        true,
        state,
    );

    // Act — тик в окне ещё видит старый статус
    let out1 = u1.run(&plan(Mode::Live, 7)).await.unwrap();

    // Assert — фаза 1: автору wakeup'а нет (финальная форма #2682,
    // согласована комментарием 8127 в #2687)
    assert_eq!(out1.wakeups, 0, "своя роль срезает эхо в fresh-окне");
    let sent1 = sessions1.prompts.lock().unwrap().join("\n");
    assert!(
        sessions1.prompts.lock().unwrap().is_empty(),
        "автор не получает свой текст обратно: {sent1}"
    );

    // Act — фаза 2: статус переведён, заступила дев-сессия
    let (u2, sessions2, _) = wake_usecase(
        vec![dev_task(64, "ses_dev_64")],
        review_window_comments("code-quality-reviewer"),
        Some(2000),
        true,
        state,
    );
    let out2 = u2.run(&plan(Mode::Live, 7)).await.unwrap();

    // Assert — вердикт доезжает держателю следующей стадии текстом
    assert_eq!(out2.wakeups, 1, "дев-сессия получила вердикт");
    let sent2 = sessions2.prompts.lock().unwrap().join("\n");
    assert!(
        sent2.contains("request_changes ревьювера"),
        "курсор ревьюера не должен съедать хвост дева: {sent2}"
    );
}

#[tokio::test]
async fn verdict_wakes_marked_holder_born_before_it() {
    // #1533 Common (ревью PR#504, мутация-инверсия члена рождения проходила
    // весь набор зелёным): помеченный держатель — норма прода. Геометрия
    // инстанса #1524: держатель Design с меткой спавна своего слота
    // (метка пишется под Slot::Design на спавне стадии); помеченный дев
    // (fast-track/респавн) — тем же способом. Читатель рождён ДО вердикта:
    // член рождения не режет вердикт — он доставляется. Два прогона:
    // MemState слеп к номеру строки (глобальный курсор), общая доска
    // сместила бы seen второго держателя чужой доставкой.
    for (number, status, slot, session) in [
        (
            62u64,
            Status::Design,
            Slot::Design,
            "ses_design_62".to_string(),
        ),
        (
            63u64,
            Status::InProgress,
            Slot::Dev,
            "ses_dev_63".to_string(),
        ),
    ] {
        let state = Arc::new(MemState(Mutex::default()));
        state.mark_own_comment("verdict", 10, None);
        state.set_last_comment_id_for("Задачи uwuwu", number, slot, &session, "old-seen");
        state.mark_spawn("Задачи uwuwu", number, slot, 1000);
        let mut holder = task(number, status);
        let mut f = TaskFields::default();
        f.set_session(slot, uwuwu_domain::SessionRef::parse(&session).unwrap());
        holder.apply_fields(f);
        let (u, sessions, state) = wake_usecase(
            vec![holder],
            vec![
                CommentRef {
                    actor_kind: String::new(),
                    actor_ref: None,
                    channel: crate::ports::CommentChannel::System,
                    id: "old-seen".into(),
                    created_ms: 500,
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
                    body: "request_changes ревьювера".into(),
                },
            ],
            Some(2000), // ход держателя закрылся до вердикта
            true,
            state,
        );
        let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
        assert_eq!(
            out.wakeups, 1,
            "слот {session}: вердикт доходит держателю, рождённому до него"
        );
        let sent = sessions.prompts.lock().unwrap().join("\n");
        assert!(sent.contains("request_changes ревьювера"), "{sent}");
        assert_eq!(
            state.last_seen_id().as_deref(),
            Some("verdict"),
            "seen двигается фактом доставки"
        );
    }
}

#[tokio::test]
async fn seventh_consecutive_request_changes_escalates() {
    // #1311: кап ревью-раундов (порог 7 — слово владельца 03.12, #1884).
    // Переход ReviewResult → InProgress — констатация request_changes
    // (ревьювер вернул строку в работу); 7-й подряд без approve эскалирует
    // строку в Needs attention с дайджестом вместо назначения 8-го раунда.
    // Баг (до фикса): attention-гвард слепа к смене статуса, цикл #1248
    // докрутился до раунда 12.
    let state = Arc::new(MemState(Mutex::default()));
    for round in 0..8u32 {
        // между кругами проходит время > кулдауна слота (фейк-часы
        // заморожены — кулдаун иначе держал бы спавн круга, #1163)
        state.0.lock().unwrap().spawn_ms.clear();
        let (u, board, _, _) = usecase_with_state(
            vec![task(40, Status::InProgress)],
            PrState::Missing,
            state.clone(),
        );
        let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
        if round == 7 {
            // 7-й подряд request_changes: эскалация вместо 8-го раунда
            let log = board.log.lock().unwrap();
            assert!(
                log.iter()
                    .any(|l| l.starts_with("status#40=NeedsAttention")),
                "7-й подряд request_changes — строка в Needs attention: {log:?}"
            );
            assert!(
                log.iter()
                    .any(|l| l.starts_with("comment#40=⚠︎ Review-round cap")),
                "дайджест эскалации владельцу: {log:?}"
            );
            assert_eq!(
                out.spawns_done, 0,
                "8-й раунд не назначается — конвейер бросает строку"
            );
            break;
        }
        assert_eq!(
            out.spawns_done, 1,
            "раунд {round}: кап не достигнут, дев работает"
        );

        // строка уезжает на ревью: In Progress → Ревью результата
        let mut t = task(40, Status::ReviewResult);
        let mut f = TaskFields::default();
        f.set_session(
            Slot::Dev,
            uwuwu_domain::SessionRef::parse(&format!("ses_dev{round}")).unwrap(),
        );
        t.apply_fields(f);
        let (u2, _, _, _) = usecase_with_state(vec![t], PrState::Missing, state.clone());
        let _ = u2.run(&plan(Mode::Live, 7)).await.unwrap();
    }
}

#[tokio::test]
async fn review_rounds_approve_resets_counter() {
    // approve (ReviewResult → Testing) — цикл сошёлся: счётчик с нуля,
    // следующий цикл считает заново и не наследует старый баланс
    let state = Arc::new(MemState(Mutex::default()));

    // request_changes #1: ReviewResult → InProgress
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((42, Status::ReviewResult));
    let (u, _, _, _) = usecase_with_state(
        vec![task(42, Status::InProgress)],
        PrState::Missing,
        state.clone(),
    );
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        state.review_rounds("B", 42),
        1,
        "первый request_changes — счёт 1"
    );

    // approve: строка уехала в тестирование — сброс
    let (u2, _, _, _) = usecase_with_state(
        vec![task(42, Status::Testing)],
        PrState::Missing,
        state.clone(),
    );
    u2.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        state.review_rounds("B", 42),
        0,
        "approve — цикл сошёлся, счётчик с нуля"
    );

    // новый цикл: снова на ревью и снова вернулся — счёт 1, не 2
    let (u3, _, _, _) = usecase_with_state(
        vec![task(42, Status::ReviewResult)],
        PrState::Missing,
        state.clone(),
    );
    u3.run(&plan(Mode::Live, 7)).await.unwrap();
    let (u4, _, _, _) = usecase_with_state(
        vec![task(42, Status::InProgress)],
        PrState::Missing,
        state.clone(),
    );
    u4.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        state.review_rounds("B", 42),
        1,
        "новый цикл после approve считается с нуля"
    );
}

#[tokio::test]
async fn test_review_cycle_counts_and_escalates_with_test_review_digest() {
    // #1413: пара тест-ревью цикла (ReviewTesting → Testing) считается
    // тем же капом; дайджест эскалации называет сессию TestReview-слота
    let state = Arc::new(MemState(Mutex::default()));

    // счёт 1: первый возврат тест-ревьювера (ReviewTesting → Testing)
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((52, Status::ReviewTesting));
    let (u, _, _, _) = usecase_with_state(
        vec![task(52, Status::Testing)],
        PrState::Missing,
        state.clone(),
    );
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        state.review_rounds("B", 52),
        1,
        "возврат тест-ревьювера — счёт 1"
    );

    // баланс 6 + ещё один возврат — кап: эскалация с TestReview-дайджестом
    state.0.lock().unwrap().review_rounds.push((53, 6));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((53, Status::ReviewTesting));
    let mut t = task(53, Status::Testing);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::TestReview,
        uwuwu_domain::SessionRef::parse("ses_test_rev_live").unwrap(),
    );
    t.apply_fields(f);
    let (u2, board, _, _) = usecase_with_state(vec![t], PrState::Missing, state.clone());
    u2.run(&plan(Mode::Live, 7)).await.unwrap();
    let log = board.log.lock().unwrap();
    let digest = log
        .iter()
        .find(|l| l.starts_with("comment#53=⚠︎ Review-round cap"))
        .expect("дайджест эскалации тест-цикла");
    assert!(
        digest.contains("the last review session: ses_test_rev_live"),
        "id тест-ревью-сессии в дайджесте: {digest}"
    );
    assert_eq!(state.review_rounds("B", 53), 0, "эскалация — свежий бюджет");
}

#[tokio::test]
async fn test_review_cycle_approve_resets_counter() {
    // #1413: approve тест-ревьювера (ReviewTesting → UserReview) — цикл
    // сошёлся, счётчик с нуля
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((54, Status::ReviewTesting));
    let (u, _, _, _) = usecase_with_state(
        vec![task(54, Status::UserReview)],
        PrState::Missing,
        state.clone(),
    );
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        state.review_rounds("B", 54),
        0,
        "approve — цикл сошёлся, счётчик с нуля"
    );
}

#[tokio::test]
async fn review_rounds_retry_spawn_does_not_count() {
    // ретрай спавна ревьювера в том же статусе (мёртвая сессия того же
    // раунда) — не request_changes: счётчик не инкрементится
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((43, Status::ReviewResult));
    state.0.lock().unwrap().spawn_ms.clear();
    let (u1, _, _, _) = usecase_with_state(
        vec![task(43, Status::ReviewResult)],
        PrState::Missing,
        state.clone(),
    );
    u1.run(&plan(Mode::Live, 7)).await.unwrap();
    state.0.lock().unwrap().spawn_ms.clear();
    let (u2, _, _, _) = usecase_with_state(
        vec![task(43, Status::ReviewResult)],
        PrState::Missing,
        state.clone(),
    );
    u2.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        state.review_rounds("B", 43),
        0,
        "спавн без смены статуса — тот же раунд"
    );
}

#[tokio::test]
async fn review_rounds_observe_mode_does_not_write() {
    // observe-режим: решения в лог, state не пишется — счётчик не двигается
    let state = Arc::new(MemState(Mutex::default()));
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((44, Status::ReviewResult));
    let (u, _, _, _) = usecase_with_state(
        vec![task(44, Status::InProgress)],
        PrState::Missing,
        state.clone(),
    );
    u.run(&plan(Mode::Observe, 7)).await.unwrap();
    assert_eq!(
        state.review_rounds("B", 44),
        0,
        "observe не накручивает счётчики"
    );
}

#[tokio::test]
async fn plan_review_loop_escalates_by_same_cap() {
    // #1311 (план-контур): цикл Design ↔ Ревью плана дыряв так же —
    // 7-й подряд request_changes плана (ReviewPlan → Design) эскалирует
    // строку вместо назначения 8-го круга
    let state = Arc::new(MemState(Mutex::default()));
    for round in 0..8u32 {
        state.0.lock().unwrap().spawn_ms.clear();
        let (u, board, _, _) = usecase_with_state(
            vec![task(45, Status::Design)],
            PrState::Missing,
            state.clone(),
        );
        let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
        if round == 7 {
            let log = board.log.lock().unwrap();
            assert!(
                log.iter()
                    .any(|l| l.starts_with("status#45=NeedsAttention")),
                "план-контур: 7-й подряд request_changes — Needs attention: {log:?}"
            );
            assert!(
                log.iter()
                    .any(|l| l.starts_with("comment#45=⚠︎ Review-round cap")),
                "дайджест эскалации владельцу: {log:?}"
            );
            assert_eq!(out.spawns_done, 0, "8-й круг плана не назначается");
            break;
        }
        assert_eq!(
            out.spawns_done, 1,
            "круг {round}: кап не достигнут, дизайнер работает"
        );

        // дизайнер отправил план на ревью: Design → Ревью плана
        let mut t = task(45, Status::ReviewPlan);
        let mut f = TaskFields::default();
        f.set_session(
            Slot::Design,
            uwuwu_domain::SessionRef::parse(&format!("ses_dsn{round}")).unwrap(),
        );
        t.apply_fields(f);
        let (u2, _, _, _) = usecase_with_state(vec![t], PrState::Missing, state.clone());
        let _ = u2.run(&plan(Mode::Live, 7)).await.unwrap();
    }
}

#[tokio::test]
async fn review_stages_isolated_master_sessions() {
    // Изоляция этапов (UC-2 #1626, п.1 постановки: «важно чтобы ревьювер
    // плана, ревьювер кода, ревьювер тестов были разными сессиями»):
    // вход в ResultReview с живой план-ревью сессией — результат-ревью
    // спавнится свежим, план-сессия не трогается
    let state = Arc::new(MemState(Mutex::default()));
    let mut t = task(35, Status::ReviewResult);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::PlanReview,
        uwuwu_domain::SessionRef::parse("ses_plan_rev").unwrap(),
    );
    t.apply_fields(f);
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((35, Status::ReviewPlan));
    let (u, board, sessions, _) = usecase_with_state(vec![t], PrState::Missing, state);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.starts_with("clear#35=")),
        "чужая (план-)сессия при входе в другую стадию не снимается: {log:?}"
    );
    assert_eq!(out.spawns_done, 1, "результат-ревью — свежая сессия");
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "первое вхождение в стадию — без компакта (компактить нечего, сессии нет)"
    );
}

#[tokio::test]
async fn stage_transition_clears_dead_review_cell() {
    // Мёртвая ячейка ревью-слота снимается переходом — спавн несёт новый
    // промпт (мастер-сессия умерла: контекст cycles утерян со смертью,
    // респавн — единственный путь, dead-путь прежний)
    let state = Arc::new(MemState(Mutex::default()));
    let mut t = task(36, Status::ReviewResult);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::ResultReview,
        uwuwu_domain::SessionRef::parse("ses_dead_rev").unwrap(),
    );
    t.apply_fields(f);
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((36, Status::InProgress));
    let (u, board, sessions, _) = usecase_with_state(vec![t], PrState::Missing, state);
    sessions
        .dead_sessions
        .lock()
        .unwrap()
        .push("ses_dead_rev".into());
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    let log = board.log.lock().unwrap();
    assert!(
        log.iter().any(|l| l.starts_with("clear#36=")),
        "мёртвая ревью-ячейка снята: {log:?}"
    );
    assert_eq!(out.spawns_done, 1, "свежая сессия заспавнена");
    assert!(
        sessions.compacted.lock().unwrap().is_empty(),
        "мёртвую сессию не компактим"
    );
}

#[tokio::test]
async fn same_round_keeps_session_no_clear() {
    // Тот же раунд (статус не менялся): сессия слота живёт, будится
    // по комментам — никакого fresh-eyes внутри раунда
    let state = Arc::new(MemState(Mutex::default()));
    let mut t = task(31, Status::ReviewResult);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::ResultReview,
        uwuwu_domain::SessionRef::parse("ses_reviewer").unwrap(),
    );
    t.apply_fields(f);
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((31, Status::ReviewResult));
    let (u, board, _, _) = usecase_with_state(vec![t], PrState::Missing, state);
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter().any(|l| l.starts_with("clear#31=")),
        "внутри раунда сессию не трогаем: {log:?}"
    );
}

#[tokio::test]
async fn low_only_approve_edit_tick_chain_does_not_count() {
    // Цепочка edit → state → тик (#1837): Low-only approve одним вызовом
    // (status + verdict) откладывает вердикт в state; тик на переходе
    // ReviewResult → InProgress сбрасывает счётчик вместо инкремента.
    // Предпосев серии 2: баг-путь (вердикт игнорируется) посчитал бы
    // третий раунд БЕЗ паркинга (3 < капа) — счётчик стал бы 3 и ассерт
    // «0» красный; Reset даёт 0. Серия 3 здесь не годится: баг-путь
    // паркует строку и тоже обнуляет счётчик — ассерт не различил бы.
    let state = Arc::new(MemState(Mutex::default()));
    let writer = crate::tasks::write::TaskWriteUseCase {
        board: board_with_rows(vec![task(42, Status::ReviewResult)]),
        fields: Arc::new(FakeFields),
        boards: vec![("uwuwu".into(), "B".into())],
        clock: Arc::new(FixedClock),
        state: state.clone(),
    };
    use crate::ports::TickStateStore as _;
    use crate::tasks::write::TaskWriter;
    state.set_review_rounds("B", 42, 2);
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((42, Status::ReviewResult));
    writer
        .edit(
            "uwuwu",
            42,
            crate::tasks::write::TaskPatch {
                status: Some(Status::InProgress),
                verdict: Some(uwuwu_domain::ReviewVerdict::Approve),
                ..Default::default()
            },
        )
        .await
        .expect("ReviewResult → In Progress с verdict: approve легален");
    assert_eq!(
        state.review_verdict("B", 42),
        Some(uwuwu_domain::ReviewVerdict::Approve),
        "write-path отложил approve"
    );
    let (u, _, _, _) = usecase_with_state(
        vec![task(42, Status::InProgress)],
        PrState::Missing,
        state.clone(),
    );
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        state.review_rounds("B", 42),
        0,
        "Low-only approve — зелёный вердикт: серия 2 разорвана в ноль (баг-путь дал бы 3-й счёт без паркинга)"
    );
    assert_eq!(
        state.review_verdict("B", 42),
        None,
        "тик потребил и стёр отложенный вердикт"
    );
}

#[tokio::test]
async fn request_changes_edit_tick_chain_counts() {
    // Контроль: request_changes по тому же каналу — инкремент, калибровка
    // капа не меняется.
    let state = Arc::new(MemState(Mutex::default()));
    let writer = crate::tasks::write::TaskWriteUseCase {
        board: board_with_rows(vec![task(42, Status::ReviewResult)]),
        fields: Arc::new(FakeFields),
        boards: vec![("uwuwu".into(), "B".into())],
        clock: Arc::new(FixedClock),
        state: state.clone(),
    };
    use crate::tasks::write::TaskWriter;
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((42, Status::ReviewResult));
    writer
        .edit(
            "uwuwu",
            42,
            crate::tasks::write::TaskPatch {
                status: Some(Status::InProgress),
                verdict: Some(uwuwu_domain::ReviewVerdict::RequestChanges),
                ..Default::default()
            },
        )
        .await
        .expect("request_changes-переход легален");
    let (u, _, _, _) = usecase_with_state(
        vec![task(42, Status::InProgress)],
        PrState::Missing,
        state.clone(),
    );
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        state.review_rounds("B", 42),
        1,
        "request_changes — счёт как раньше"
    );
}

#[tokio::test]
async fn invisible_turnaround_between_ticks_clears_stale_approve() {
    // Окно A→B→A (#1837): approve → In Progress и возврат в Result review
    // между тиками. Возврат идёт статусной записью без вердикта —
    // write-path стирает approve до потребления; следующий request_changes
    // по каналу считается как раньше (stale-approve не маскирует счёт).
    let state = Arc::new(MemState(Mutex::default()));
    let writer = crate::tasks::write::TaskWriteUseCase {
        board: board_with_rows(vec![task(42, Status::ReviewResult)]),
        fields: Arc::new(FakeFields),
        boards: vec![("uwuwu".into(), "B".into())],
        clock: Arc::new(FixedClock),
        state: state.clone(),
    };
    use crate::tasks::write::TaskWriter;
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((42, Status::ReviewResult));

    // A → B: Low-only approve с вердиктом
    writer
        .edit(
            "uwuwu",
            42,
            crate::tasks::write::TaskPatch {
                status: Some(Status::InProgress),
                verdict: Some(uwuwu_domain::ReviewVerdict::Approve),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    // B → A: дев сдал работу — возврат без вердикта стирает approve
    writer
        .edit(
            "uwuwu",
            42,
            crate::tasks::write::TaskPatch {
                status: Some(Status::ReviewResult),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        state.review_verdict("B", 42),
        None,
        "невидимый тику оборот стёр approve на стороне записи"
    );

    // Настоящий подсчитанный раунд: request_changes по каналу (тик — счёт 1)
    writer
        .edit(
            "uwuwu",
            42,
            crate::tasks::write::TaskPatch {
                status: Some(Status::InProgress),
                verdict: Some(uwuwu_domain::ReviewVerdict::RequestChanges),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let (u, _, _, _) = usecase_with_state(
        vec![task(42, Status::InProgress)],
        PrState::Missing,
        state.clone(),
    );
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        state.review_rounds("B", 42),
        1,
        "request_changes — счёт как раньше"
    );

    // Хвост — два безвердиктных перехода (дев сдал, владелец вернул в
    // работу): возврат — None-класс, счёт не трогает; счётная пара без
    // вердикта — счёт как раньше (2): счётчик живёт дальше без маскировки
    // стёртым stale approve.
    writer
        .edit(
            "uwuwu",
            42,
            crate::tasks::write::TaskPatch {
                status: Some(Status::ReviewResult),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let (u2, _, _, _) = usecase_with_state(
        vec![task(42, Status::ReviewResult)],
        PrState::Missing,
        state.clone(),
    );
    u2.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        state.review_rounds("B", 42),
        1,
        "возврат дева — None-класс: счёт серии не тронут"
    );
    writer
        .edit(
            "uwuwu",
            42,
            crate::tasks::write::TaskPatch {
                status: Some(Status::InProgress),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let (u3, _, _, _) = usecase_with_state(
        vec![task(42, Status::InProgress)],
        PrState::Missing,
        state.clone(),
    );
    u3.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        state.review_rounds("B", 42),
        2,
        "безвердиктный ход владельца после стёртого stale approve — счёт как раньше (1 → 2), а не Reset"
    );
}

#[tokio::test]
async fn low_only_approve_at_cap_does_not_park_the_row() {
    // #1837, главный сценарий постановки в сборе: серия 6 × request_changes,
    // 7-й переход счётной пары — Low-only approve. Классификатор даёт Reset,
    // но эскалационная ветка тика живёт рядом — пиним её фактическое молчание:
    // парковки в Needs attention с дайджестом нет, конвейер живёт (дев-раунд
    // назначается). Сам по себе «счётчик 0» Reset от парковки не отличает
    // (ложный паркинг тоже обнуляет) — различают review_flagged, спавн и
    // журнал борда ниже; мутация «вердикт игнорируется» роняет тест на них.
    let state = Arc::new(MemState(Mutex::default()));
    seed_review_series(&state, 42, 6, Status::ReviewResult);
    let writer = verdict_chain_writer(&state, 42, Status::ReviewResult);
    use crate::tasks::write::TaskWriter;
    writer
        .edit(
            "uwuwu",
            42,
            crate::tasks::write::TaskPatch {
                status: Some(Status::InProgress),
                verdict: Some(uwuwu_domain::ReviewVerdict::Approve),
                ..Default::default()
            },
        )
        .await
        .expect("Low-only approve на 7-м переходе легален");
    let (u, board, _, _) = usecase_with_state(
        vec![task(42, Status::InProgress)],
        PrState::Missing,
        state.clone(),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        state.review_rounds("B", 42),
        0,
        "счётчик в нуле после approve на серии 6 (Reset или парковка — различают ассерты ниже)"
    );
    assert_eq!(
        out.review_flagged, 0,
        "ветка капа молчала: эскалации с дайджестом нет"
    );
    assert_eq!(
        out.spawns_done, 1,
        "конвейер живёт: дев-раунд назначен, строку не бросили"
    );
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter()
            .any(|l| l.starts_with("status#42=NeedsAttention")),
        "строка не уходит в Needs attention: {log:?}"
    );
    assert!(
        !log.iter()
            .any(|l| l.starts_with("comment#42=⚠︎ Review-round cap")),
        "дайджест капа владельцу не постится: {log:?}"
    );
    assert_eq!(
        state.review_verdict("B", 42),
        None,
        "тик потребил отложенный approve"
    );
}

#[tokio::test]
async fn test_review_pair_low_only_approve_breaks_streak() {
    // Вторая дефектная пара постановки (#1837): ReviewTesting → Testing —
    // на ней едет Low-only approve тест-ревьювера (approve-with-notes
    // возвращает строку в Testing). Цепочка edit → state → тик: серия 6,
    // approve даёт Reset в 0; баг-путь (вердикт игнорируется) посчитал бы
    // седьмой раунд и запарковал строку — ассерт «0» красный, соседние
    // ассерты (review_flagged, журнал) ловят и вариант с паркингом на серии 7.
    let state = Arc::new(MemState(Mutex::default()));
    seed_review_series(&state, 44, 6, Status::ReviewTesting);
    let writer = verdict_chain_writer(&state, 44, Status::ReviewTesting);
    use crate::tasks::write::TaskWriter;
    writer
        .edit(
            "uwuwu",
            44,
            crate::tasks::write::TaskPatch {
                status: Some(Status::Testing),
                verdict: Some(uwuwu_domain::ReviewVerdict::Approve),
                ..Default::default()
            },
        )
        .await
        .expect("approve тест-ревьювера на паре ReviewTesting → Testing легален");
    assert_eq!(
        state.review_verdict("B", 44),
        Some(uwuwu_domain::ReviewVerdict::Approve),
        "write-path отложил approve тест-ревью-пары"
    );
    let (u, board, _, _) = usecase_with_state(
        vec![task(44, Status::Testing)],
        PrState::Missing,
        state.clone(),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        state.review_rounds("B", 44),
        0,
        "approve на тест-паре — Reset (баг-путь дал бы 3-й счёт без паркинга)"
    );
    assert_eq!(
        out.review_flagged, 0,
        "ветка капа молчала: эскалации с дайджестом нет"
    );
    let log = board.log.lock().unwrap();
    assert!(
        !log.iter()
            .any(|l| l.starts_with("status#44=NeedsAttention")),
        "строка не уходит в Needs attention: {log:?}"
    );
    assert!(
        !log.iter()
            .any(|l| l.starts_with("comment#44=⚠︎ Review-round cap")),
        "дайджест капа владельцу не постится: {log:?}"
    );
    assert_eq!(
        state.review_verdict("B", 44),
        None,
        "тик потребил отложенный approve"
    );
}

#[tokio::test]
async fn cap_budget_renews_after_approve_reset() {
    // Обратная сторона Reset: approve разрывает серию не навсегда — после
    // сброса кап снова считает «подряд request_changes», 7-й после сброса
    // эскалирует строку. Пин калибровки против перегиба фиксa (approve
    // обязан рвать серию, а не выключать кап до конца жизни строки).
    // Предпосев 2: баг-путь на сброс-переходе дал бы 3-й счёт без паркинга
    // — ассерт «0» красный; ложный паркинг до капа исключён порогом.
    let state = Arc::new(MemState(Mutex::default()));
    seed_review_series(&state, 43, 2, Status::ReviewResult);
    let writer = verdict_chain_writer(&state, 43, Status::ReviewResult);
    use crate::tasks::write::TaskWriter;

    // сброс: Low-only approve ревьювера
    writer
        .edit(
            "uwuwu",
            43,
            crate::tasks::write::TaskPatch {
                status: Some(Status::InProgress),
                verdict: Some(uwuwu_domain::ReviewVerdict::Approve),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let (u0, board0, _, _) = usecase_with_state(
        vec![task(43, Status::InProgress)],
        PrState::Missing,
        state.clone(),
    );
    let out0 = u0.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        state.review_rounds("B", 43),
        0,
        "сброс серии (баг-путь дал бы 3-й счёт без паркинга)"
    );
    assert_eq!(
        out0.review_flagged, 0,
        "approve на серии не эскалирует: ветка капа молчала"
    );

    // гард лога держим в блоке — через awaits цикла ниже его тянуть нельзя
    // (clippy await_holding_lock)
    {
        let log0 = board0.log.lock().unwrap();
        assert!(
            !log0
                .iter()
                .any(|l| l.starts_with("status#43=NeedsAttention")),
            "ложного паркинга на сброс-переходе нет: {log0:?}"
        );
        assert!(
            !log0
                .iter()
                .any(|l| l.starts_with("comment#43=⚠︎ Review-round cap")),
            "дайджест капа на сброс-переходе не постится: {log0:?}"
        );
    }

    // новая серия: 7 подряд request_changes по каналу
    for round in 0..7u32 {
        // между кругами проходит время > кулдауна слота (фейк-часы
        // заморожены — кулдаун иначе держал бы спавн круга, #1163)
        state.0.lock().unwrap().spawn_ms.clear();

        // дев сдал работу: возврат без вердикта — ре-энтри, счёт не трогает
        verdict_chain_writer(&state, 43, Status::InProgress)
            .edit(
                "uwuwu",
                43,
                crate::tasks::write::TaskPatch {
                    status: Some(Status::ReviewResult),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let (u1, _, _, _) = usecase_with_state(
            vec![task(43, Status::ReviewResult)],
            PrState::Missing,
            state.clone(),
        );
        let _ = u1.run(&plan(Mode::Live, 7)).await.unwrap();

        // ревьювер вернул строку: request_changes по каналу
        verdict_chain_writer(&state, 43, Status::ReviewResult)
            .edit(
                "uwuwu",
                43,
                crate::tasks::write::TaskPatch {
                    status: Some(Status::InProgress),
                    verdict: Some(uwuwu_domain::ReviewVerdict::RequestChanges),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let (u2, board2, _, _) = usecase_with_state(
            vec![task(43, Status::InProgress)],
            PrState::Missing,
            state.clone(),
        );
        let out = u2.run(&plan(Mode::Live, 7)).await.unwrap();
        if round == 6 {
            // 7-й подряд request_changes после сброса — кап по новой серии
            assert_eq!(
                out.review_flagged, 1,
                "7-й подряд после сброса — эскалация (кап жив)"
            );
            assert_eq!(
                out.spawns_done, 0,
                "8-й раунд не назначается — конвейер бросает строку"
            );
            let log = board2.log.lock().unwrap();
            assert!(
                log.iter()
                    .any(|l| l.starts_with("status#43=NeedsAttention")),
                "7-й подряд request_changes после сброса — строка в Needs attention: {log:?}"
            );
            assert!(
                log.iter()
                    .any(|l| l.starts_with("comment#43=⚠︎ Review-round cap")),
                "дайджест эскалации владельцу: {log:?}"
            );
        } else {
            assert_eq!(
                state.review_rounds("B", 43),
                round + 1,
                "раунд {round} новой серии: счёт продолжается с нуля"
            );
            assert_eq!(out.review_flagged, 0, "до капа — без эскалации");
        }
    }
}
