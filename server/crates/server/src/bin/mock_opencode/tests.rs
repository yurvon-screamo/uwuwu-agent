use super::*;

#[test]
fn task_number_from_title() {
    assert_eq!(task_number_of("#42 Ревью результата"), Some(42));
    assert_eq!(task_number_of("#7 Ответ на вопрос"), Some(7));
    assert_eq!(task_number_of("без номера"), None);
    assert_eq!(task_number_of("⏰ крон · штамп"), None);
}

#[test]
fn wave_numbers_from_prompt() {
    let prompt = "Аналитика волны (проект p) — строки в Analys, пачка целиком:\n\n\
                  - #12 «фикс»\n- #15 «идея»\n\nДействуй по методичке.\n\
                  остальной текст с числами 99 не считается";
    assert_eq!(wave_numbers(prompt), vec![12, 15]);
    assert!(wave_numbers("нет списка").is_empty());
}

#[test]
fn stage_markers_map_to_canon_transitions() {
    // маркеры приходят из источника (STAGE_PROMPTS spawn_prompt,
    // ANALYST*_WAVE_MARKER волн) — копий нет, связка механическая;
    // проверяется сам маппинг «маркер → канон-статус» мока
    let stage_status = |slot| match slot {
        uwuwu_domain::Slot::Design => "Plan review",
        uwuwu_domain::Slot::Dev => "Result review",
        uwuwu_domain::Slot::PlanReview => "In Progress",
        uwuwu_domain::Slot::ResultReview => "Testing",
        uwuwu_domain::Slot::Test => "Testing review",
        uwuwu_domain::Slot::TestReview => "Review",
    };
    for (slot, marker) in uwuwu_usecase::STAGE_PROMPTS {
        let (_, status, _) = stage_action_of_prompt(marker).unwrap();
        assert_eq!(status, stage_status(*slot), "маркер «{marker}»");
    }
    let wave = uwuwu_usecase::ANALYST_WAVE_MARKER.replace("{project}", "p");
    let (_, status, _) = stage_action_of_prompt(&wave).unwrap();
    assert_eq!(status, "Review Analys", "волна аналитика");
    let review_wave = uwuwu_usecase::ANALYST_REVIEW_WAVE_MARKER.replace("{project}", "p");
    let (_, status, _) = stage_action_of_prompt(&review_wave).unwrap();
    assert_eq!(status, "Todo", "волна ревью аналитики");
    // триаж выведен (#1135): старого маркера нет; русские легаси-маркеры
    // круга 1 больше не матчатся (мёртвый контракт не пинится)
    assert_ne!(
        stage_action_of_prompt("Триаж черновика #5").unwrap().0,
        "triage"
    );
    assert_ne!(
        stage_action_of_prompt("стадия утряски: изучи постановку")
            .unwrap()
            .0,
        "design",
        "легаси-русский маркер мёртв после #1383"
    );
    // wakeup/крон/дример — без перехода статуса
    assert_eq!(
        stage_action_of_prompt("Wakeup: new comments on task")
            .unwrap()
            .1,
        ""
    );
    assert_eq!(stage_action_of_prompt("Cron run «X»").unwrap().1, "");
}

#[test]
fn test_review_scripted_verdicts_follow_canon() {
    // #1413: сценарные вердикты тест-контура — гиркин-ветки; маркеры —
    // из STAGE_PROMPTS-констант (канон #1383), не копии
    let test_marker = uwuwu_usecase::STAGE_PROMPTS
        .iter()
        .find(|(slot, _)| *slot == uwuwu_domain::Slot::Test)
        .map(|(_, m)| *m)
        .unwrap();
    let (stage, status, _) = stage_action_of_prompt(test_marker).unwrap();
    assert_eq!((stage, status), ("test", "Testing review"));
    let test_review_marker = uwuwu_usecase::STAGE_PROMPTS
        .iter()
        .find(|(slot, _)| *slot == uwuwu_domain::Slot::TestReview)
        .map(|(_, m)| *m)
        .unwrap();
    let (stage, status, _) = stage_action_of_prompt(test_review_marker).unwrap();
    assert_eq!((stage, status), ("test-review", "Review"));
    // action_for_status: wakeup-путь по текущему статусу строки —
    // доменный парсер принимает и канон, и легаси-русское имя
    let (next, _) = action_for_status("Testing");
    assert_eq!(next, "Testing review");
    let (next, _) = action_for_status("Testing review");
    assert_eq!(next, "Review");
    let (next_legacy, _) = action_for_status("Тестирование");
    assert_eq!(
        next_legacy, "Testing review",
        "легаси-имя резолвится в тот же переход"
    );
}

#[test]
fn every_mock_status_assignment_is_canonical_key() {
    // Регресс-пин тест-круга #1413: RC-ветка test-review слала "Testing" —
    // строка не является ключом parse_status (канон «Тестирование»):
    // серверный гард резал правку («переход ReviewTesting → Empty вне
    // канона конвейера»), строка зависала в «Ревью тестирования»,
    // сценарный ключ "test-review:request_changes" не работал вживую
    // (дефолтный стенд ветку не гоняет — только approve-путь). Каждый
    // литерал присваивания статуса в драйвере обязан быть канон-ключом
    // носителя; скан по исходнику ловит класс целиком (прецедент —
    // mock_route_coverage: скан литералов вместо ручной таблицы).
    const SRCS: &[&str] = &[
        include_str!("../mock_opencode.rs"),
        include_str!("state.rs"),
        include_str!("logic.rs"),
        include_str!("sessions.rs"),
        include_str!("listings.rs"),
        include_str!("control.rs"),
        include_str!("prompt.rs"),
        include_str!("agent.rs"),
        include_str!("agent_act.rs"),
        include_str!("tail.rs"),
        include_str!("routes.rs"),
        include_str!("routes_drive.rs"),
        include_str!("routes_session.rs"),
    ];
    let needle = "status = \"";
    let mut scanned: Vec<&str> = Vec::new();
    for src in SRCS {
        let mut i = 0;
        while let Some(pos) = src[i..].find(needle) {
            let start = i + pos + needle.len();
            let Some(end) = src[start..].find('"') else {
                panic!("литерал статуса оборван (offset {start})");
            };
            scanned.push(&src[start..start + end]);
            i = start + end;
        }
    }
    assert!(
        scanned.len() >= 5,
        "скан должен находить все сайты присваивания: {scanned:?}"
    );
    for s in &scanned {
        assert!(
            !matches!(uwuwu_usecase::parse_status(s), uwuwu_domain::Status::Empty),
            "мок шлёт невалидный статус-ключ «{s}» — гард режет правку"
        );
    }
}

fn mock_session(id: &str) -> MockSession {
    MockSession {
        id: id.into(),
        agent: "developer".into(),
        title: format!("#{id} задача"),
        directory: "/tmp/checkout".into(),
        model: String::new(),
        model_variant: None,
        parent_id: None,
        updated_ms: 0,
        outcome: String::new(),
        tokens_in: 0,
        tokens_out: 0,
        busy: false,
        busy_ms: 0,
        idle_ms: 0,
        dead: false,
        reply: None,
        turn_ms: None,
        shell_messages: Vec::new(),
        compaction_ms: None,
        compacted_ms: None,
    }
}

/// Порядок хвоста (#2232): пока компакция бежит, свежий ответ спавна
/// не обгоняет running-маркер — гейт читает голову хвоста и обязан
/// видеть маркер, иначе сигнал stall.compaction_running теряется.
#[tokio::test]
async fn running_compaction_marker_stays_at_tail_head_despite_reply() {
    let store = Arc::new(Store::default());
    let mut s = mock_session("ses_running");
    s.compaction_ms = Some(100);
    s.reply = Some((200, "spawn reply".into()));
    store
        .sessions
        .lock()
        .expect("store")
        .insert(s.id.clone(), s);
    let (status, Json(body)) = message_tail(store, "ses_running".into()).await;
    assert_eq!(status, StatusCode::OK);
    let data = body["data"].as_array().expect("хвост — массив");
    assert_eq!(data[0]["type"], "compaction", "голова — маркер: {data:?}");
    assert_eq!(data[0]["status"], "running");
}

/// Обратная сторона (#1993): ответ после ЗАВЕРШЁННОЙ компакции
/// уводит активность вперёд — голова assistant, следом completed.
#[tokio::test]
async fn reply_after_completed_compaction_leads_the_tail() {
    let store = Arc::new(Store::default());
    let mut s = mock_session("ses_done");
    s.compacted_ms = Some(100);
    s.reply = Some((200, "spawn reply".into()));
    store
        .sessions
        .lock()
        .expect("store")
        .insert(s.id.clone(), s);
    let (status, Json(body)) = message_tail(store, "ses_done".into()).await;
    assert_eq!(status, StatusCode::OK);
    let data = body["data"].as_array().expect("хвост — массив");
    assert_eq!(data[0]["type"], "assistant", "голова — ответ: {data:?}");
    assert_eq!(data[1]["type"], "compaction");
    assert_eq!(data[1]["status"], "completed");
}

/// Граница строгого `>` (#2267, тест): ответ ровно в миллисекунду
/// завершённой компакции не «после» неё — completed остаётся головой.
#[tokio::test]
async fn reply_at_compaction_instant_does_not_lead_the_tail() {
    let store = Arc::new(Store::default());
    let mut s = mock_session("ses_edge");
    s.compacted_ms = Some(100);
    s.reply = Some((100, "spawn reply".into()));
    store
        .sessions
        .lock()
        .expect("store")
        .insert(s.id.clone(), s);
    let (status, Json(body)) = message_tail(store, "ses_edge".into()).await;
    assert_eq!(status, StatusCode::OK);
    let data = body["data"].as_array().expect("хвост — массив");
    assert_eq!(
        data[0]["type"], "compaction",
        "голова — completed: {data:?}"
    );
    assert_eq!(data[0]["status"], "completed");
}

/// Пагинация листинга сборки (#2562): order=asc разворачивает хвост
/// в хронологию, limit+cursor режут на непересекающиеся страницы,
/// у каждого элемента есть id (гард сборки их требует).
#[tokio::test]
async fn message_listing_paginates_asc_with_ids() {
    let store = Arc::new(Store::default());
    let mut s = mock_session("ses_page");
    s.shell_messages = vec![(100, "cmd".into(), "out".into())];
    s.reply = Some((200, "spawn reply".into()));
    store
        .sessions
        .lock()
        .expect("store")
        .insert(s.id.clone(), s);
    let q = |limit: usize, order: Option<&str>, cursor: Option<&str>| MessageQuery {
        limit: Some(limit),
        order: order.map(str::to_string),
        cursor: cursor.map(str::to_string),
    };
    let (status, Json(page1)) =
        message_tail_q(store.clone(), "ses_page".into(), q(1, Some("asc"), None)).await;
    assert_eq!(status, StatusCode::OK);
    let first = &page1["data"][0];
    assert!(
        first["id"].as_str().is_some_and(|i| !i.is_empty()),
        "{first}"
    );
    let next = page1["cursor"]["next"]
        .as_str()
        .expect("cursor.next")
        .to_string();
    let (_s, Json(page2)) =
        message_tail_q(store, "ses_page".into(), q(1, Some("asc"), Some(&next))).await;
    let second = &page2["data"][0];
    assert_ne!(first["id"], second["id"], "страницы не пересекаются");
}

/// running поверх completed (#2267, тест): гард running-маркера
/// доминирует — свежий ответ не обгоняет ни одну compaction-запись.
#[tokio::test]
async fn running_marker_dominates_completed_and_reply() {
    let store = Arc::new(Store::default());
    let mut s = mock_session("ses_both");
    s.compaction_ms = Some(300);
    s.compacted_ms = Some(100);
    s.reply = Some((400, "spawn reply".into()));
    store
        .sessions
        .lock()
        .expect("store")
        .insert(s.id.clone(), s);
    let (status, Json(body)) = message_tail(store, "ses_both".into()).await;
    assert_eq!(status, StatusCode::OK);
    let data = body["data"].as_array().expect("хвост — массив");
    assert_eq!(data[0]["type"], "compaction", "голова — маркер: {data:?}");
    assert_eq!(data[0]["status"], "running");
    assert_eq!(data[1]["status"], "completed");
}
