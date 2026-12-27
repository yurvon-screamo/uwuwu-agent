//! Будильники и доставка: коммент-хвосты, verdict-окна, self-эхо.

use super::*;
use std::sync::atomic::AtomicU64;

/// Пин lifecycle-роутинга (#1248): будильник живой stage-сессии routed-проекта
/// ходит в гейтвей проекта; дефолтный prompt не получил.
#[tokio::test]
async fn wakeup_prompt_routes_to_project_executor() {
    let mut t = task(440, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev_live").unwrap(),
    );
    t.apply_fields(f);
    let default_gw = Arc::new(FakeSessions::new());

    // активность сессии старше коммента — fresh-доставка
    let named_gw = Arc::new(FakeSessions {
        activity_ms: Some(1000),
        ..FakeSessions::new()
    });
    let u = routed_usecase(
        vec![t],
        vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "c1".into(),
            database_id: None,
            created_ms: 3000,
            body: "свежий коммент".into(),
        }],
        Arc::new(FixedClock),
        default_gw.clone(),
        named_gw.clone(),
    );
    let out = u.run(&routed_plan(Mode::Live)).await.unwrap();
    assert_eq!(out.wakeups, 1, "будильник доставлен");
    let named_prompts = named_gw.prompts.lock().unwrap();
    assert!(
        named_prompts.iter().any(|p| p.contains("Wakeup")),
        "wakeup-prompt на гейтвее проекта: {named_prompts:?}"
    );
    assert!(
        default_gw.prompts.lock().unwrap().is_empty(),
        "дефолтный гейтвей wakeup-prompt НЕ получил"
    );
}

/// #2399 ревью: wakeup-доставка фильтрует промпт-хвост по видимым
/// каналам слота: своя пара (Dev) и пользовательский видны, чужой
/// парный (Test) в промпт не едет; пробуждение при этом происходит.
#[tokio::test]
async fn wakeup_prompt_filters_foreign_pair_channel() {
    let state = Arc::new(MemState(Mutex::default()));
    // Метка рождения до комментов: хвост без seen-курсора иначе сжат
    // до последнего комментария (born_tail).
    state.mark_spawn("Задачи uwuwu", 441, Slot::Dev, 2000);
    let mk = |id: &str, channel: crate::ports::CommentChannel, ms: u64, body: &str| CommentRef {
        actor_kind: String::new(),
        actor_ref: None,
        channel,
        id: id.into(),
        database_id: None,
        created_ms: ms,
        body: body.into(),
    };
    let (u, sessions, _state) = wake_usecase(
        vec![dev_task(441, "ses_dev_441")],
        vec![
            mk(
                "c-dev",
                crate::ports::CommentChannel::Dev,
                3000,
                "пара разработки",
            ),
            mk(
                "c-test",
                crate::ports::CommentChannel::Test,
                4000,
                "чужая пара тестов",
            ),
            mk(
                "c-user",
                crate::ports::CommentChannel::User,
                5000,
                "вопрос владельца",
            ),
        ],
        Some(1000),
        true,
        state,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "видимые комменты будят как прежде");
    let prompts = sessions.prompts.lock().unwrap();
    let wake = prompts
        .iter()
        .find(|p| p.contains("Wakeup"))
        .expect("wakeup-промпт доставлен");
    assert!(wake.contains("пара разработки"), "{wake}");
    assert!(wake.contains("вопрос владельца"), "{wake}");
    assert!(
        !wake.contains("чужая пара тестов"),
        "чужой парный канал в промпт слота не едет: {wake}"
    );
}

/// #2695 (симметрия #2687): вердикт ревьюера результата (канал Dev) будит
/// живую сессию тестера на входе в Testing — межпарная доставка B2 с
/// меткой канала. На мастере до фикса: wakeups=0 (фильтр режет Dev,
/// re-entry pending нет).
#[tokio::test]
async fn reviewer_verdict_wakes_live_tester_session() {
    let state = Arc::new(MemState(Mutex::default()));
    // Метка рождения до вердикта + seen-курсор слота Test до вердикта:
    // хвост после курсора — ровно вердикт ревьюера.
    state.mark_spawn("Задачи uwuwu", 2695, Slot::Test, 2000);
    state.set_last_comment_id_for("Задачи uwuwu", 2695, Slot::Test, "ses_tester_2695", "c0");
    let mut t = task(2695, Status::Testing);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Test,
        uwuwu_domain::SessionRef::parse("ses_tester_2695").unwrap(),
    );
    t.apply_fields(f);
    let mk = |id: &str, channel: crate::ports::CommentChannel, ms: u64, body: &str| CommentRef {
        actor_kind: String::new(),
        actor_ref: None,
        channel,
        id: id.into(),
        database_id: None,
        created_ms: ms,
        body: body.into(),
    };
    let (u, sessions, _state) = wake_usecase(
        vec![t],
        vec![
            mk("c0", crate::ports::CommentChannel::Test, 1000, "старый"),
            mk(
                "c-verdict",
                crate::ports::CommentChannel::Dev,
                3000,
                "reviewer verdict: approve",
            ),
        ],
        Some(1500),
        true,
        state,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "вердикт ревьюера будит тестера (#2695)");
    let prompts = sessions.prompts.lock().unwrap();
    let wake = prompts
        .iter()
        .find(|p| p.contains("Wakeup"))
        .expect("wakeup-промпт доставлен");
    assert!(
        wake.contains("reviewer verdict: approve"),
        "тело вердикта в промпте: {wake}"
    );
    assert!(
        wake.contains("[channel dev]"),
        "межпарный коммент помечен каналом: {wake}"
    );
}

/// #2682 S1(g): дев-семья — держатели Design и Dev срезают оба штампа
/// (`design` и `developer`) в fresh-окне, когда реестровый член молчит
/// (активность старше коммента, пост своим не помечен — геометрия волны).
#[tokio::test]
async fn dev_family_holders_slice_both_role_stamps_2682() {
    for (number, holder_slot, holder_status, session, stamp) in [
        (
            442u64,
            Slot::Design,
            Status::Design,
            "ses_design2682",
            "developer",
        ),
        (
            443u64,
            Slot::Dev,
            Status::InProgress,
            "ses_dev2682",
            "design",
        ),
    ] {
        let state = Arc::new(MemState(Mutex::default()));
        state.mark_spawn("Задачи uwuwu", number, holder_slot, 500);
        state.set_last_comment_id_for("Задачи uwuwu", number, holder_slot, session, "old-seen");
        let mut holder = task(number, holder_status);
        let mut f = TaskFields::default();
        f.set_session(
            holder_slot,
            uwuwu_domain::SessionRef::parse(session).unwrap(),
        );
        holder.apply_fields(f);
        let (u, sessions, _state) = wake_usecase(
            vec![holder],
            vec![
                CommentRef {
                    actor_kind: String::new(),
                    actor_ref: None,
                    channel: crate::ports::CommentChannel::System,
                    id: "old-seen".into(),
                    created_ms: 1000,
                    database_id: None,
                    body: "старое".into(),
                },
                CommentRef {
                    actor_kind: stamp.into(),
                    actor_ref: None,
                    channel: crate::ports::CommentChannel::Dev,
                    id: "own-post".into(),
                    created_ms: 3000,
                    database_id: None,
                    body: "свой пост семейной сессии".into(),
                },
            ],
            Some(2000), // fresh-окно: активность старше поста
            true,
            state,
        );
        let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
        assert_eq!(
            out.wakeups, 0,
            "{holder_slot:?} срезает штамп {stamp} в fresh-окне (#2682)"
        );
        assert!(
            sessions.prompts.lock().unwrap().is_empty(),
            "{holder_slot:?}: семейный пост автору не возвращается"
        );
    }
}

#[tokio::test]
async fn own_comment_of_holding_session_is_not_delivered_and_baseline_stays() {
    // #1204 (self-эхо): агент опубликовал коммент в свой ход, ход закрылся
    // (активность новее коммента) — эхо-будки нет. #1533 уточняет контракт:
    // читатель (спавн до коммента) — автор эха, хвост адресован следующему
    // держателю — seen не двигается. Эхо дальше не приедет: срез гасит его
    // на каждом тике, при смешанном хвосте доставляется только чужой
    // (mixed_tail), свежий читатель следующего раунда поглотит его рождением.
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_own_comment("own-echo", 10, None);

    // геометрия прод-эха: seen-бейзлайн стоит, хвост = свой коммент
    let (u, sessions, state) = wake_tail(state, "old-seen", "own-echo", "мой отчёт");
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 0, "свой коммент не будит");
    assert!(sessions.prompts.lock().unwrap().is_empty());
    assert_eq!(
        state.last_seen_id().as_deref(),
        Some("old-seen"),
        "читатель родился до коммента — хвост ждёт следующего держателя (#1533)"
    );
}

#[tokio::test]
async fn own_comment_older_than_reader_birth_is_sliced_and_baseline_moves() {
    // #1204 (транзишн-класс NOTICED, live-репродакция 16.11): MCP-коммент,
    // опубликованный до спавна свежей сессии (seen-бейзлайна нет, активность
    // новее коммента — спавн и ход после поста), не доставляется
    // idle-фоллбеком: хвост целиком свой → тихий сдвиг бейзлайна.
    // #1533: сдвиг теперь требует метки рождения (спавн после коммента) —
    // свежий читатель поглощает недостижимый хвост. Имя = ассерт:
    // коммент старше рождения читателя → срез и сдвиг.
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_own_comment("triage-echo", 10, None);
    state.mark_spawn("Задачи uwuwu", 61, Slot::Dev, 7000);
    let (u, sessions, state) = wake_usecase(
        vec![dev_task(61, "ses_dev_61")],
        vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "triage-echo".into(),
            database_id: None,
            created_ms: 3000,
            body: "старый триаж-коммент".into(),
        }],
        Some(5000),
        true,
        state,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 0, "коммент до спавна не будит свежую сессию");
    assert!(sessions.prompts.lock().unwrap().is_empty());
    assert_eq!(
        state.last_seen_id().as_deref(),
        Some("triage-echo"),
        "бейзлайн тихо встал на последний — эхо не вернётся следующим тиком"
    );
}

/// #2016 (ревью r2, Low-4): коммент юзера, изданный до рождения сессии,
/// покрыт спавн-промптом и не приходит wakeup'ом — член рождения работает
/// для всех комментов, а не только для реестровых постов сервера.
#[tokio::test]
async fn pre_birth_user_comment_is_not_delivered_as_wakeup() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_spawn("Задачи uwuwu", 65, Slot::Dev, 2000);
    let (u, sessions, state) = wake_usecase(
        vec![dev_task(65, "ses_dev_65")],
        vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "older-user".into(),
            database_id: None,
            created_ms: 1500,
            body: "ответ владельца до рождения сессии".into(),
        }],
        Some(1000),
        true,
        state,
    );

    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.wakeups, 0, "дородовой коммент не будит новую сессию");
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "спавн-промпт уже покрыл коммент"
    );
    assert_eq!(
        state.last_seen_id().as_deref(),
        Some("older-user"),
        "курсор сдвигается поглощением — ретрая не будет"
    );
}

#[tokio::test]
async fn mixed_tail_delivers_foreign_comments_only() {
    // #1204: хвост из своего и чужого — чужой доставляется, свой срезается,
    // seen двигается на фактический последний (здесь — чужой).
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_own_comment("own-echo", 10, None);
    state.set_last_comment_id_for("Задачи uwuwu", 61, Slot::Dev, "ses_dev_61", "old-seen");
    let (u, sessions, state) = wake_usecase(
        vec![dev_task(61, "ses_dev_61")],
        vec![
            CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: "old-seen".into(),
                database_id: None,
                created_ms: 1000,
                body: "старое".into(),
            },
            CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: "own-echo".into(),
                database_id: None,
                created_ms: 3000,
                body: "мой отчёт".into(),
            },
            CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: "owner-reply".into(),
                database_id: None,
                created_ms: 7000,
                body: "ответ владельца".into(),
            },
        ],
        Some(5000),
        true,
        state,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "чужой будит");
    let sent = sessions.prompts.lock().unwrap().join("\n");
    assert!(sent.contains("ответ владельца"), "чужой в доставке: {sent}");
    assert!(!sent.contains("мой отчёт"), "свой срезан: {sent}");
    assert_eq!(
        state.last_seen_id().as_deref(),
        Some("owner-reply"),
        "seen на фактическом последнем"
    );
}

#[tokio::test]
async fn user_comment_wakes_holder_as_before() {
    // #1204 (регресс-гард): юзерский коммент мимо реестра — будит как
    // раньше, даже если создан в окно активности сессии.
    let state = Arc::new(MemState(Mutex::default()));
    let (u, sessions, _) = wake_usecase(
        vec![dev_task(61, "ses_dev_61")],
        vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "user-q".into(),
            database_id: None,
            created_ms: 3000,
            body: "вопрос владельца".into(),
        }],
        Some(5000),
        true,
        state,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1);
    let sent = sessions.prompts.lock().unwrap().join("\n");
    assert!(sent.contains("вопрос владельца"));
}

#[tokio::test]
async fn fresh_agent_comment_of_another_stage_wakes_holder() {
    // #1204 (регресс-гард): вердикт другой стадии (в реестре — любой
    // MCP-пост, но свежее активности адресата) — foreign, будит.
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_own_comment("verdict", 10, None);
    let (u, sessions, _) = wake_usecase(
        vec![dev_task(61, "ses_dev_61")],
        vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "verdict".into(),
            database_id: None,
            created_ms: 7000,
            body: "request_changes ревьювера".into(),
        }],
        Some(5000),
        true,
        state,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1);
    let sent = sessions.prompts.lock().unwrap().join("\n");
    assert!(sent.contains("request_changes"));
}

/// Сцена пинов #2789: релейный `owner_answer` с посессионной меткой
/// заданной идентичности читается активным держателем `ses_dev_61`
/// (активность новее поста — по времени своё эхо не отличить, режет
/// только тождество идентичности). Различие сцен — только литералы.
fn relay_wake_scene(mark_identity: &str, comment_id: &str) -> (TickUseCase, Arc<FakeSessions>) {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_own_comment(comment_id, 10, Some(mark_identity));
    let (u, sessions, _) = wake_usecase(
        vec![dev_task(61, "ses_dev_61")],
        vec![CommentRef {
            actor_kind: "owner".into(),
            actor_ref: Some("owner_answer".into()),
            channel: crate::ports::CommentChannel::User,
            id: comment_id.into(),
            database_id: None,
            created_ms: 3000,
            body: "владелец: бери работу".into(),
        }],
        Some(5000),
        true,
        state,
    );
    (u, sessions)
}

/// #2789 (граница (б) #2733): релейный `owner_answer` внешнего
/// вызывающего — посессионная метка чужой сессии; активный держатель
/// слота НЕ срезает его как своё эхо и получает будилку.
#[tokio::test]
async fn relay_of_foreign_session_wakes_active_holder_2789() {
    let (u, sessions) = relay_wake_scene("ses_caller_2789", "relay-foreign");
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "чужой релей будит активного держателя");
    let sent = sessions.prompts.lock().unwrap().join("\n");
    assert!(sent.contains("бери работу"));
}

/// #2789: та же сцена с читателем = сессии вызывающего — своё эхо
/// срезано, эхо-будки нет (вторая половина UC-1).
#[tokio::test]
async fn relay_of_calling_session_is_sliced_for_the_caller_2789() {
    let (u, sessions) = relay_wake_scene("ses_dev_61", "relay-own");
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 0, "своё эхо вызывающего срезано");
    assert!(sessions.prompts.lock().unwrap().is_empty());
}

/// Семантика тестового дубля реестра (#2789): метка с идентичностью
/// срезает только тождественного читателя. Production-реестр теми же
/// ассертами держат пины state.rs/state_pg_contract; имя честно
/// называет стаб, а не production-путь.
#[tokio::test]
async fn memstate_identity_mark_rules_stub_semantics_2789() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_own_comment("relay-oauth", 10, Some("oauth:Claude"));
    assert!(
        !state.own_comment("relay-oauth", Some("ses_dev_61")),
        "метка внешнего исполнителя сессию фабрики не срезает"
    );
    assert!(
        state.own_comment("relay-oauth", Some("oauth:Claude")),
        "метка срезает только тождественную идентичность"
    );
    assert!(
        !state.own_comment("relay-oauth", None),
        "читатель без идентичности посессионной меткой не срезается"
    );
}

#[tokio::test]
async fn own_comment_mid_turn_with_live_journal_is_not_delivered() {
    // #1204 Low-2 (детерминированная часть): свой коммент в активном ходе
    // (журнал жив — активность ≥ коммента) не доставляется и seen не
    // двигает — доставка повторится после ответа (at-least-once).
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_own_comment("own-echo", 10, None);
    let (u, sessions, state) = wake_usecase(
        vec![dev_task(61, "ses_dev_61")],
        vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "own-echo".into(),
            database_id: None,
            created_ms: 3000,
            body: "мой отчёт".into(),
        }],
        Some(5000),
        false,
        state,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 0);
    assert!(sessions.prompts.lock().unwrap().is_empty());
    assert!(
        state.last_seen_id().is_none(),
        "seen не двигается при работающем агенте — доставка повторится"
    );
}

#[tokio::test]
async fn fresh_reader_consumes_stale_registry_tail_without_delivery() {
    // #1533 (член рождения own-среза): реестр-комменты, изданные ДО рождения
    // читателя (spawn-метка новее коммента), не доставляются свежей сессии
    // даже с пустым журналом (активности нет) — спавн-промпт уже несёт
    // контекст (#1204, триаж-класс) — и поглощаются: такой хвост не
    // достанется этому слоту ни в одном будущем раунде.
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_own_comment("triage-echo", 10, None);
    state.mark_spawn("Задачи uwuwu", 61, Slot::Dev, 7000);
    let (u, sessions, state) = wake_usecase(
        vec![dev_task(61, "ses_dev_61")],
        vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "triage-echo".into(),
            database_id: None,
            created_ms: 3000,
            body: "старый триаж-коммент".into(),
        }],
        None, // пустой журнал свежей сессии
        true,
        state,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 0, "коммент до рождения читателя не будит");
    assert!(sessions.prompts.lock().unwrap().is_empty());
    assert_eq!(
        state.last_seen_id().as_deref(),
        Some("triage-echo"),
        "поглощено: читатель родился после коммента — хвост недостижим"
    );
}

#[tokio::test]
async fn unknown_activity_fails_open_and_delivers_tail() {
    // #1204 (fail-open): активность недоступна — срез не делается,
    // лишняя эхо-будка лучше потерянного коммента (семантика TS).
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_own_comment("own-echo", 10, None);
    let (u, sessions, state) = wake_usecase(
        vec![dev_task(61, "ses_dev_61")],
        vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "own-echo".into(),
            database_id: None,
            created_ms: 3000,
            body: "мой отчёт".into(),
        }],
        None,
        true,
        state,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "без активности — доставляем всё");
    let sent = sessions.prompts.lock().unwrap().join("\n");
    assert!(sent.contains("мой отчёт"));
    assert_eq!(state.last_seen_id().as_deref(), Some("own-echo"));
}

#[tokio::test]
async fn mcp_comment_marks_registry_with_node_id() {
    // #1204 (Low-1 ревью): единственная точка маркировки — writer.comment()
    // кладёт node_id ответа поста в реестр; own-тест wake-пути режет эхо
    // именно по этому id. Лента фейка честная (пост попадает в контрольное
    // чтение #1331).
    let board = Arc::new(CommentBoard::default());
    let state = Arc::new(MemState(Mutex::default()));
    let writer = crate::tasks::write::TaskWriteUseCase {
        board: board.clone(),
        fields: Arc::new(FakeFields),
        boards: vec![("uwuwu".into(), "B".into())],
        clock: Arc::new(FixedClock),
        state: state.clone(),
    };
    use crate::tasks::write::TaskWriter;
    writer.comment(61, "мой отчёт", None).await.unwrap();
    assert!(
        state.own_comment("fakec-1", None),
        "MCP-пост промаркирован node_id ответа"
    );
}

#[tokio::test]
async fn empty_node_id_post_is_not_marked() {
    // #1204 (ветка fail-open маркировки): пустой node_id (нестандартный
    // ответ POST) не попадает в реестр — коммент доставлен, срез не врёт.
    let board = Arc::new(CloseBoard {
        boards: vec![("B".into(), vec![61])],
        log: Mutex::default(),
        unreadable: false,
    });
    let state = Arc::new(MemState(Mutex::default()));
    let writer = crate::tasks::write::TaskWriteUseCase {
        board: board.clone(),
        fields: Arc::new(FakeFields),
        boards: vec![("uwuwu".into(), "B".into())],
        clock: Arc::new(FixedClock),
        state: state.clone(),
    };
    use crate::tasks::write::TaskWriter;
    writer.comment(61, "текст", None).await.unwrap();
    assert!(
        !state.own_comment("", None),
        "пустой id не маркируется — иначе empty-id класс давал бы ложные срезы"
    );
}

/// Пин агента слота на будильнике (#1300): доставка хода дев-строке
/// предваряется switch_agent — легаси-безымянная дев-сессия получает
/// developer до промпта (инцидент #1044: wake перебросил кости резолва
/// исполнителя, ход делал аналитик).
#[tokio::test]
async fn wake_pins_the_slot_agent() {
    let (u, sessions, _) = wake_usecase(
        vec![dev_task(1, "ses_dev")],
        vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "c1".into(),
            database_id: None,
            created_ms: 3000,
            body: "владелец: продолжай".into(),
        }],
        Some(1000),
        true, // ход завершён (idle) — доставка сразу
        Arc::new(MemState(Mutex::default())),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "wakeup доставлен");
    let switched = sessions.switched.lock().unwrap();
    assert!(
        switched.iter().any(|s| s == "ses_dev|developer"),
        "wake пинит developer на дев-сессии до промпта: {switched:?}"
    );
}

/// #1923: wakeup в живую сессию актуализирует модель по текущей карте
/// ДО доставки коммента — карта сменилась (#1919), сессия жива и держит
/// старую модель; промпт не должен уходить в сессию со stale-моделью.
#[tokio::test]
async fn wakeup_actualizes_live_session_model_before_comment_prompt() {
    let task = dev_task(1, "ses_dev");
    let expected = crate::spawn_models::models_fixture()
        .for_agent_shifted(Agent::Developer, task.complexity());
    let expected_target = format!("ses_dev|{}", model_label(&expected));
    let (u, sessions, _) = wake_usecase(
        vec![task],
        vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "c1".into(),
            database_id: None,
            created_ms: 3000,
            body: "владелец: продолжай".into(),
        }],
        Some(1000),
        true,
        Arc::new(MemState(Mutex::default())),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.wakeups, 1, "wakeup доставлен");
    let switched = sessions.switched_models.lock().unwrap();
    assert!(
        switched.iter().any(|s| s == &expected_target),
        "wakeup актуализирует модель живой сессии по текущей карте: {switched:?}"
    );
    let events = sessions.wake_events.lock().unwrap();
    let switch_at = events
        .iter()
        .position(|e| e.starts_with("switch-model|ses_dev"))
        .expect("смена модели живой сессии перед промптом (#1923)");
    let prompt_at = events
        .iter()
        .position(|e| e.starts_with("prompt|ses_dev"))
        .expect("промпт доставлен");
    assert!(
        switch_at < prompt_at,
        "сначала switch-model, потом prompt: {events:?}"
    );
}

/// #2878: direct-строка — wakeup доставляется без актуализации:
/// модель сессии не свитчим к карте, промпт уходит как есть.
#[tokio::test]
async fn wakeup_direct_task_does_not_actualize_model_2878() {
    let mut task = dev_task(1, "ses_dev");
    task.set_direct(true);
    let expected = crate::spawn_models::models_fixture()
        .for_agent_shifted(Agent::Developer, task.complexity());
    let expected_target = format!("ses_dev|{}", model_label(&expected));
    let (u, sessions, _) = wake_usecase(
        vec![task],
        vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "c1".into(),
            database_id: None,
            created_ms: 3000,
            body: "владелец: продолжай".into(),
        }],
        Some(1000),
        true,
        Arc::new(MemState(Mutex::default())),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

    assert_eq!(out.wakeups, 1, "wakeup direct-строки доставлен");
    let switched = sessions.switched_models.lock().unwrap();
    assert!(
        !switched.iter().any(|s| s == &expected_target),
        "direct не актуализируется к карте: {switched:?}"
    );
    let events = sessions.wake_events.lock().unwrap();
    assert!(
        events.iter().any(|e| e.starts_with("prompt|ses_dev")),
        "промпт ушёл в текущую модель сессии: {events:?}"
    );
    assert!(
        !events.iter().any(|e| e.starts_with("switch-model|ses_dev")),
        "switch-model не звался вообще: {events:?}"
    );
}

/// #1933: ось сложности. Смена `Complexity` строки доезжает до живой
/// сессии: тик считает модель по текущей сложности (сдвиг алиаса
/// flash → common), а не по спавн-модели сессии. Пин держит путь
/// «сложность → for_stage → switch_model» на ось, где модели всплывают:
/// smart строка (план-ревью) при Low уходит в flash-модель, при Regular
/// остаётся smart. Синтетика фикстура (uwuwu#2312): flash и common —
/// разные raw-модели, сдвиг пинится и по ключу алиаса.
#[tokio::test]
async fn complexity_change_actualizes_live_session_model() {
    use uwuwu_domain::Complexity;

    let models = crate::spawn_models::models_fixture();
    let regular = models.for_agent_shifted(Agent::Developer, Complexity::Regular);
    let high = models.for_agent_shifted(Agent::Developer, Complexity::High);
    assert_ne!(
        models.alias_for_key_shifted("developer", Complexity::Regular),
        models.alias_for_key_shifted("developer", Complexity::High),
        "сдвиг алиаса по сложности виден по ключу"
    );

    // Направление оси: каждая сложность — своя модель живой сессии.
    for (complexity, expected) in [(Complexity::Regular, &regular), (Complexity::High, &high)] {
        let mut task = dev_task(1, "ses_dev");
        task.set_complexity(complexity);
        let (u, sessions, _) = wake_usecase(
            vec![task],
            vec![CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: "c1".into(),
                database_id: None,
                created_ms: 3000,
                body: "владелец: продолжай".into(),
            }],
            Some(1000),
            true,
            Arc::new(MemState(Mutex::default())),
        );
        let out = u.run(&plan(Mode::Live, 7)).await.unwrap();

        assert_eq!(out.wakeups, 1, "wakeup доставлен ({complexity:?})");
        let target = format!("ses_dev|{}", model_label(expected));
        let switched = sessions.switched_models.lock().unwrap();
        assert!(
            switched.iter().any(|s| s == &target),
            "модель живой сессии пересчитана по сложности {complexity:?}: {switched:?}"
        );
    }
}

/// CUP-гвард будильника (#1231): доставка промпта в idle-сессию — новый
/// ход, тот же LLM-слот. При полном капе будильник откладывается;
/// seen-маркер не пишется — доставка повторится на свободном тике
/// (комменты не теряются).
#[tokio::test]
async fn wakeup_held_when_cup_full() {
    // #1231: доставка промпта в idle-сессию — новый ход, тот же LLM-слот.
    // При полном капе будильник откладывается; seen-маркер не пишется —
    // доставка повторится на свободном тике (комменты не теряются).
    let state = Arc::new(MemState(Mutex::default()));
    let mut t = task(170, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_wake_170").unwrap(),
    );
    t.apply_fields(f);
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![t]),
        log: Mutex::default(),
        comments: vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "c1".into(),
            database_id: None,
            created_ms: 3000,
            body: "свежий коммент владельца".into(),
        }],
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let sessions = Arc::new(FakeSessions {
        agent_pin_fails: AtomicBool::new(false),
        activity_ms: Some(1000), // коммент свежее активности сессии → fresh
        ..Default::default()
    });

    // сама строка idle + чужой ход в полёте — единый кап занят
    for (id, busy) in [("ses_wake_170", false), ("ses_other", true)] {
        sessions
            .extra
            .lock()
            .unwrap()
            .push(crate::ports::SessionInfo {
                id: id.into(),
                parent_id: None,
                title: String::new(),
                agent: String::new(),
                directory: String::new(),
                updated_ms: 0,
                outcome: "succeeded".into(),
                total_tokens: 0,
                busy,
            });
    }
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
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        prs: prs.clone(),
        state: state.clone(),
        ..base_usecase()
    };
    let out = u.run(&plan(Mode::Live, 1)).await.unwrap();
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "при полном капе будильник не доставляется"
    );
    assert_eq!(out.wakeups, 0);
    assert_eq!(out.wakeups_deferred, 1);
    assert!(
        state.last_seen_id().is_none(),
        "seen не пишется — доставка повторится на свободном тике"
    );
}

#[tokio::test]
async fn wakeup_delivery_occupies_cup_slot() {
    // Доставленный будильник занимает слот капа в этом же тике (#1231):
    // кандидат на спавн после доставки ждёт следующего тика — массовый
    // штурм комментариев/бэклога не плодит ходы сверх капа.
    let state = Arc::new(MemState(Mutex::default()));
    let mut woken = task(180, Status::InProgress);
    let mut fw = TaskFields::default();
    fw.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_wake_180").unwrap(),
    );
    woken.apply_fields(fw);
    let candidate = task(181, Status::InProgress);
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![woken, candidate]),
        log: Mutex::default(),
        comments: vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "c180".into(),
            database_id: None,
            created_ms: 3000,
            body: "свежий коммент владельца".into(),
        }],
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let sessions = Arc::new(FakeSessions {
        agent_pin_fails: AtomicBool::new(false),
        activity_ms: Some(1000),
        ..Default::default()
    });
    sessions
        .extra
        .lock()
        .unwrap()
        .push(crate::ports::SessionInfo {
            id: "ses_wake_180".into(),
            parent_id: None,
            title: String::new(),
            agent: String::new(),
            updated_ms: 0,
            outcome: "succeeded".into(),
            total_tokens: 0,
            directory: String::new(),
            busy: false,
        });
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
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sessions.clone())),
        prs: prs.clone(),
        state: state.clone(),
        ..base_usecase()
    };
    let out = u.run(&plan(Mode::Live, 1)).await.unwrap();
    assert_eq!(
        sessions.prompts.lock().unwrap().len(),
        1,
        "будильник доставлен"
    );
    assert_eq!(out.wakeups, 1);
    assert_eq!(
        out.held_cup, 1,
        "слот занят доставленным ходом — кандидат ждёт следующего тика"
    );
    assert_eq!(out.spawns_done, 0);
}

#[tokio::test]
async fn undelivered_comment_is_not_marked_seen() {
    // #1206 (гонка доставки): коммент, созданный во время работы агента
    // (активность новее коммента), не доставлен — и seen помечать нельзя:
    // пометка навсегда прячет коммент от будильника (агент ждёт
    // ревьювера, ревьювер — агента). После завершения хода коммент
    // доставляется следующим тиком.
    let mut t = task(60, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev_60").unwrap(),
    );
    t.apply_fields(f);

    // агент «работает»: активность новее коммента → fresh=false
    let state = Arc::new(MemState(Mutex::default()));
    let (u, _, sessions, _) = {
        let board = Arc::new(FakeBoard {
            rows: std::sync::Mutex::new(vec![t]),
            log: Mutex::default(),
            fields_fails: AtomicBool::new(false),
            set_session_fails: false,
            set_pr_fails: AtomicBool::new(false),
            clear_session_fails: AtomicBool::new(false),
            status_fails: AtomicBool::new(false),
            comments_fails: AtomicBool::new(false),
            comment_fails: AtomicBool::new(false),
            comments: vec![CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: "verdict".into(),
                database_id: None,
                created_ms: 3000,
                body: "вердикт".into(),
            }],
        });
        let sess = Arc::new(FakeSessions {
            agent_pin_fails: AtomicBool::new(false),
            switched: Mutex::default(),
            prompts: Mutex::default(),
            spawned: Mutex::default(),
            activity_ms: Some(5000),
            content_pos: ContentPos::default(),
            compacted_activity_ms: AtomicU64::new(0),
            dead_sessions: Mutex::default(),
            list_fails: false,
            idle_reply: false,
            specs: Mutex::default(),
            live: Mutex::default(),
            busy_ids: Mutex::default(),
            extra: Mutex::default(),
            create_preflight_fails: AtomicBool::new(false),
            prompt_fails: false,
            prompt_rate_limited_times: std::sync::atomic::AtomicU64::new(0),
            prompt_lost: Mutex::default(),
            prompt_lost_all: false,
            deleted: Mutex::default(),
            activity_fails_sessions: Mutex::default(),
            liveness_unknown: false,
            unknown_sessions: Mutex::default(),
            usage_fails_sessions: Mutex::default(),
            compact_fails: false,
            compact_mark_probe: None,
            compact_mark_at_post: Mutex::default(),
            aborted: Mutex::default(),
            abort_fails: AtomicBool::new(false),
            switched_models: Mutex::default(),
            wake_events: Mutex::default(),
            switch_model_fails: AtomicBool::new(false),
            switch_model_unchanged: false,
            spawn_probe: AtomicBool::new(true),
            usage: Mutex::default(),

            compacted: Mutex::default(),
            compaction_ms: Mutex::default(),
            compaction_fails: AtomicBool::new(false),
            compaction_calls: std::sync::atomic::AtomicUsize::new(0),
            background_busy_age: None,
            jobs_err_sessions: Mutex::default(),
            jobs_calls: std::sync::atomic::AtomicUsize::new(0),
            background_busy_by_session: Mutex::default(),
            assistant_reply: Mutex::default(),
            turn_probe: Mutex::default(),
            turn_probe_fails: std::sync::atomic::AtomicBool::new(false),
            turn_probe_calls: std::sync::atomic::AtomicUsize::new(0),
            moved: Mutex::default(),
            tokens_by_session: Mutex::default(),
        });
        let prs = Arc::new(FakePrs {
            state: PrState::Missing,
            merges: Mutex::default(),
            merge_fails: AtomicBool::new(false),
            probes: Mutex::default(),
            url: Mutex::default(),
            head_sha: Mutex::default(),
            probe_fails: AtomicBool::new(false),
        });
        let uc = TickUseCase {
            board: board.clone(),
            sessions: Arc::new(SessionRouter::uniform(sess.clone())),
            prs: prs.clone(),
            state: state.clone(),
            ..base_usecase()
        };
        (uc, board, sess, prs)
    };
    u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "коммент старее активности — доставка откладывается"
    );
    assert!(
        state.last_seen_id().is_none(),
        "недоставленный коммент не помечается seen — иначе потерян навсегда"
    );

    // агент завершил ход ДО коммента (активность ниже времени коммента —
    // fresh-путь), тот же seen-стейт: следующий тик доставляет коммент
    let mut t2 = task(60, Status::InProgress);
    let mut f2 = TaskFields::default();
    f2.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev_60").unwrap(),
    );
    t2.apply_fields(f2);
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![t2]),
        log: Mutex::default(),
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
        comments: vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "verdict".into(),
            database_id: None,
            created_ms: 3000,
            body: "вердикт".into(),
        }],
    });
    let sess2 = Arc::new(FakeSessions {
        agent_pin_fails: AtomicBool::new(false),
        switched: Mutex::default(),
        prompts: Mutex::default(),
        spawned: Mutex::default(),
        activity_ms: Some(1000),
        content_pos: ContentPos::default(),
        compacted_activity_ms: AtomicU64::new(0),
        dead_sessions: Mutex::default(),
        list_fails: false,
        idle_reply: false,
        specs: Mutex::default(),
        live: Mutex::default(),
        busy_ids: Mutex::default(),
        extra: Mutex::default(),
        create_preflight_fails: AtomicBool::new(false),
        prompt_fails: false,
        prompt_rate_limited_times: std::sync::atomic::AtomicU64::new(0),
        prompt_lost: Mutex::default(),
        prompt_lost_all: false,
        deleted: Mutex::default(),
        activity_fails_sessions: Mutex::default(),
        liveness_unknown: false,
        unknown_sessions: Mutex::default(),
        usage_fails_sessions: Mutex::default(),
        compact_fails: false,
        compact_mark_probe: None,
        compact_mark_at_post: Mutex::default(),
        aborted: Mutex::default(),
        abort_fails: AtomicBool::new(false),
        switched_models: Mutex::default(),
        wake_events: Mutex::default(),
        switch_model_fails: AtomicBool::new(false),
        switch_model_unchanged: false,
        spawn_probe: AtomicBool::new(true),
        usage: Mutex::default(),

        compacted: Mutex::default(),
        compaction_ms: Mutex::default(),
        compaction_fails: AtomicBool::new(false),
        compaction_calls: std::sync::atomic::AtomicUsize::new(0),
        background_busy_age: None,
        jobs_err_sessions: Mutex::default(),
        jobs_calls: std::sync::atomic::AtomicUsize::new(0),
        background_busy_by_session: Mutex::default(),
        assistant_reply: Mutex::default(),
        turn_probe: Mutex::default(),
        turn_probe_fails: std::sync::atomic::AtomicBool::new(false),
        turn_probe_calls: std::sync::atomic::AtomicUsize::new(0),
        moved: Mutex::default(),
        tokens_by_session: Mutex::default(),
    });
    let u2 = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sess2.clone())),
        state,
        ..base_usecase()
    };
    let out = u2.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "коммент доставлен после завершения хода");
    assert!(!sess2.prompts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn multi_comment_tail_delivered_together() {
    // #1206 Common-1: несколько комментов за один непрерывный ход агента
    // (вердикт ревьювера + ответ владельца) доставляются одним промптом —
    // доставка только последнего поглощала промежуточные навсегда
    let mut t = task(61, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev_61").unwrap(),
    );
    t.apply_fields(f);

    // seen = агентский коммент "A": после него накопились два непрочитанных
    let state = Arc::new(MemState(Mutex::default()));
    state.set_last_comment_id_for("B", 61, Slot::Dev, "ses_dev_61", "A");
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![t]),
        log: Mutex::default(),
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
        comments: vec![
            CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: "A".into(),
                database_id: None,
                created_ms: 900,
                body: "агентский отчёт".into(),
            },
            CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: "c1".into(),
                database_id: None,
                created_ms: 950,
                body: "вердикт ревьювера".into(),
            },
            CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: "c2".into(),
                database_id: None,
                created_ms: 980,
                body: "ответ владельца".into(),
            },
        ],
    });
    let sess = Arc::new(FakeSessions {
        agent_pin_fails: AtomicBool::new(false),
        switched: Mutex::default(),
        prompts: Mutex::default(),
        spawned: Mutex::default(),
        activity_ms: Some(900),
        content_pos: ContentPos::default(),
        compacted_activity_ms: AtomicU64::new(0),
        dead_sessions: Mutex::default(),
        list_fails: false,
        idle_reply: false,
        specs: Mutex::default(),
        live: Mutex::default(),
        busy_ids: Mutex::default(),
        extra: Mutex::default(),
        create_preflight_fails: AtomicBool::new(false),
        prompt_fails: false,
        prompt_rate_limited_times: std::sync::atomic::AtomicU64::new(0),
        prompt_lost: Mutex::default(),
        prompt_lost_all: false,
        deleted: Mutex::default(),
        activity_fails_sessions: Mutex::default(),
        liveness_unknown: false,
        unknown_sessions: Mutex::default(),
        usage_fails_sessions: Mutex::default(),
        compact_fails: false,
        compact_mark_probe: None,
        compact_mark_at_post: Mutex::default(),
        aborted: Mutex::default(),
        abort_fails: AtomicBool::new(false),
        switched_models: Mutex::default(),
        wake_events: Mutex::default(),
        switch_model_fails: AtomicBool::new(false),
        switch_model_unchanged: false,
        spawn_probe: AtomicBool::new(true),
        usage: Mutex::default(),

        compacted: Mutex::default(),
        compaction_ms: Mutex::default(),
        compaction_fails: AtomicBool::new(false),
        compaction_calls: std::sync::atomic::AtomicUsize::new(0),
        background_busy_age: None,
        jobs_err_sessions: Mutex::default(),
        jobs_calls: std::sync::atomic::AtomicUsize::new(0),
        background_busy_by_session: Mutex::default(),
        assistant_reply: Mutex::default(),
        turn_probe: Mutex::default(),
        turn_probe_fails: std::sync::atomic::AtomicBool::new(false),
        turn_probe_calls: std::sync::atomic::AtomicUsize::new(0),
        moved: Mutex::default(),
        tokens_by_session: Mutex::default(),
    });
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sess.clone())),
        state: state.clone(),
        ..base_usecase()
    };
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1);
    let prompts = sess.prompts.lock().unwrap();
    let sent = prompts.join("\n");
    assert!(
        sent.contains("вердикт ревьювера") && sent.contains("ответ владельца"),
        "хвост доставлен целиком одним промптом: {prompts:?}"
    );

    // seen продвинулся на последний коммент хвоста
    assert_eq!(state.last_seen_id().as_deref(), Some("c2"));
}

#[tokio::test]
async fn inflight_comment_delivered_after_agent_reply() {
    // High-1 #1206: коммент создан ВО ВРЕМЯ хода агента (активность новее
    // коммента — fresh=false навсегда, активность монотонна). После ответа
    // агента (последнее сообщение — финальный ассистентский) хвост
    // доставляется немедленно, без часового сталла
    let mut t = task(62, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev_62").unwrap(),
    );
    t.apply_fields(f);
    let state = Arc::new(MemState(Mutex::default()));
    state.set_last_comment_id_for("B", 62, Slot::Dev, "ses_dev_62", "A");
    let board = Arc::new(FakeBoard {
        rows: std::sync::Mutex::new(vec![t]),
        log: Mutex::default(),
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
        comments: vec![CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: "verdict".into(),
            database_id: None,
            created_ms: 3000,
            body: "вердикт ревьювера".into(),
        }],
    });

    // агент ответил ПОСЛЕ коммента: activity 5000 > created 3000 — но ход
    // завершён (idle_reply: последнее сообщение — финальный ответ)
    let sess = Arc::new(FakeSessions {
        agent_pin_fails: AtomicBool::new(false),
        activity_ms: Some(5000),
        content_pos: ContentPos::default(),
        idle_reply: true,
        create_preflight_fails: AtomicBool::new(false),
        prompt_fails: false,
        prompt_rate_limited_times: std::sync::atomic::AtomicU64::new(0),
        prompt_lost: Mutex::default(),
        prompt_lost_all: false,
        deleted: Mutex::default(),
        ..Default::default()
    });
    let u = TickUseCase {
        board: board.clone(),
        sessions: Arc::new(SessionRouter::uniform(sess.clone())),
        state,
        ..base_usecase()
    };
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "in-flight коммент доставлен после ответа");
    assert!(sess
        .prompts
        .lock()
        .unwrap()
        .iter()
        .any(|p| p.contains("вердикт ревьювера")));
}

/// Геометрия хвоста wake-тестов: строка 61 с дев-сессией, курсор ставится
/// на `seen`, коммент `tail` идёт после него; активность новее хвоста, ход
/// завершён (idle) — пин проходит ветвью «после курсора», не «seen нет».
fn wake_tail(
    state: Arc<MemState>,
    seen: &str,
    tail_id: &str,
    tail_body: &str,
) -> (TickUseCase, Arc<FakeSessions>, Arc<MemState>) {
    state.set_last_comment_id_for("B", 61, Slot::Dev, "ses_dev_61", seen);
    wake_usecase(
        vec![dev_task(61, "ses_dev_61")],
        vec![
            CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: seen.into(),
                database_id: None,
                created_ms: 1000,
                body: "старое".into(),
            },
            CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: tail_id.into(),
                database_id: None,
                created_ms: 3000,
                body: tail_body.into(),
            },
        ],
        Some(5000),
        true,
        state,
    )
}

/// #2007 (тест-ревью Common): адресованный коммент (вопрос/ответ роли) —
/// не материал будильника. Держатель на нём не просыпается, а курсор уходит
/// за него: иначе Q&A всплывёт следующим тиком обычным wakeup'ом, и класс
/// «Q&A-комменты будят держателя», закрытый задачей, вернётся через хвост.
#[tokio::test]
async fn addressed_comment_in_the_tail_wakes_nobody_and_moves_the_cursor() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_addressed_comment("B", 61, "q-and-a");
    let (u, sessions, state) =
        wake_tail(state, "old-seen", "q-and-a", "**Вопрос q-1 к роли tester**");
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 0, "адресованный коммент держателя не будит");
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "промпта «Wakeup: new comments» нет"
    );
    assert_eq!(
        state.last_seen_id().as_deref(),
        Some("q-and-a"),
        "курсор уходит за адресованный — иначе тот всплывёт следующим тиком"
    );
}

#[tokio::test]
async fn first_wakeup_without_seen_delivers_all_after_reader_birth() {
    // #2281/#2320: сессии без seen-курсора первый wakeup несёт оба
    // коммента новее рождения, дородовой срезан.
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_spawn("Задачи uwuwu", 61, Slot::Dev, 2000);
    let (u, sessions, state) = wake_usecase(
        vec![dev_task(61, "ses_dev_61")],
        vec![
            CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: "before-birth".into(),
                database_id: None,
                created_ms: 1500,
                body: "дородовой коммент".into(),
            },
            CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: "verdict".into(),
                database_id: None,
                created_ms: 3000,
                body: "вердикт ревьюера".into(),
            },
            CommentRef {
                actor_kind: String::new(),
                actor_ref: None,
                channel: crate::ports::CommentChannel::System,
                id: "later".into(),
                database_id: None,
                created_ms: 7000,
                body: "чужой коммент после".into(),
            },
        ],
        Some(1000),
        true,
        state,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "первый wakeup доставлен");
    let sent = sessions.prompts.lock().unwrap().join("\n");
    assert!(
        sent.contains("вердикт ревьюера"),
        "промежуточный вердикт в теле: {sent}"
    );
    assert!(
        sent.contains("чужой коммент после"),
        "последний в теле: {sent}"
    );
    assert!(
        !sent.contains("дородовой коммент"),
        "дородовой срезан: {sent}"
    );
    assert_eq!(
        state.last_seen_id().as_deref(),
        Some("later"),
        "курсор встал на последний — путь не повторяется"
    );
}

fn tail_comment(id: &str, created_ms: u64) -> CommentRef {
    CommentRef {
        actor_kind: String::new(),
        actor_ref: None,
        channel: crate::ports::CommentChannel::System,
        id: id.into(),
        database_id: None,
        created_ms,
        body: format!("тело {id}"),
    }
}

#[test]
fn tail_after_seen_without_cursor_returns_all_newer_than_birth() {
    use crate::pipeline::actions::tail_after_seen;

    let comments = vec![
        tail_comment("old", 1000),
        tail_comment("at-birth", 2000),
        tail_comment("verdict", 3000),
        tail_comment("later", 7000),
    ];
    let tail = tail_after_seen(comments, None, Some(2000));
    let ids: Vec<&str> = tail.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["verdict", "later"],
        "строго новее рождения, границы нет"
    );
}

#[test]
fn tail_after_seen_washed_cursor_returns_all_newer_than_birth() {
    use crate::pipeline::actions::tail_after_seen;

    let comments = vec![tail_comment("verdict", 3000), tail_comment("later", 7000)];
    let tail = tail_after_seen(comments, Some("washed-away"), Some(2000));
    let ids: Vec<&str> = tail.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["verdict", "later"],
        "обе ветки отсутствия курсора — одно правило"
    );
}

#[test]
fn tail_after_seen_empty_birth_filter_falls_back_to_last() {
    use crate::pipeline::actions::tail_after_seen;

    // Пустой результат по фильтру рождения запрещён: иначе ломается
    // поглощение бейзлайна (birth-пины :72/:108 обязаны остаться).
    let comments = vec![tail_comment("only", 1500), tail_comment("last", 1800)];
    let tail = tail_after_seen(comments, None, Some(2000));
    let ids: Vec<&str> = tail.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, vec!["last"]);
}

#[test]
fn tail_after_seen_no_birth_mark_keeps_last_only() {
    use crate::pipeline::actions::tail_after_seen;

    let comments = vec![tail_comment("a", 3000), tail_comment("b", 7000)];
    let tail = tail_after_seen(comments, None, None);
    let ids: Vec<&str> = tail.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, vec!["b"], "без метки рождения — прежняя семантика");
}

#[test]
fn tail_after_seen_old_spawn_mark_delivers_whole_journal_since_birth() {
    use crate::pipeline::actions::tail_after_seen;

    // Пин принятого объёма (#2320 Low-1): старая метка слота, без
    // курсора три чужих коммента после рождения — все три.
    let comments = vec![
        tail_comment("ancient", 10),
        tail_comment("c1", 3000),
        tail_comment("c2", 4000),
        tail_comment("c3", 7000),
    ];
    let tail = tail_after_seen(comments, None, Some(2000));
    let ids: Vec<&str> = tail.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, vec!["c1", "c2", "c3"]);
}
