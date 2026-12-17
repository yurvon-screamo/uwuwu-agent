//! Тестерские пины мягкого пинга fail-цикла (#2687): событие после
//! доставленного вердикта и недоставляемый новейший коммент без
//! fallback на более старый.

use super::*;

fn cm(id: &str, channel: crate::ports::CommentChannel, ms: u64, body: &str) -> CommentRef {
    CommentRef {
        actor_kind: "agent".into(),
        actor_ref: None,
        channel,
        id: id.into(),
        database_id: None,
        created_ms: ms,
        body: body.into(),
    }
}

struct PingClock;
impl Clock for PingClock {
    fn utc_minute(&self) -> UtcMinute {
        UtcMinute {
            minute_of_day: 100,
            weekday: 3,
        }
    }
    fn now_ms(&self) -> u64 {
        PING_NOW
    }
}
const PING_NOW: u64 = 100_000_000;

/// #2687: wakeup вердикта уже доставлен (активность дева новее вердикта) —
/// мягкий пинг не переобъявляет вердикт и не печатает отвергнутую фразу.
#[tokio::test]
async fn soft_ping_after_delivered_verdict_uses_common_lead() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_status_entry("B", 472, PING_NOW - 20 * 60_000);
    state.set_last_comment_id_for("B", 472, Slot::Dev, "ses_dev_472", "verdict-472");
    let mut t = task(472, Status::InProgress);
    let mut f = TaskFields::default();
    f.set_session(
        Slot::Dev,
        uwuwu_domain::SessionRef::parse("ses_dev_472").unwrap(),
    );
    t.apply_fields(f);
    let sessions = FakeSessions {
        activity_ms: Some(PING_NOW - 16 * 60_000),
        idle_reply: true,
        ..FakeSessions::new()
    };
    let (u, _, sessions, prs) = fixture_usecase(
        vec![t],
        vec![cm(
            "verdict-472",
            crate::ports::CommentChannel::Test,
            PING_NOW - 22 * 60_000,
            "Статус: fail\nвердикт",
        )],
        state,
        Arc::new(PingClock),
        sessions,
    );
    super::tester_gate::set_head(&prs, Some("head472"));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.soft_pings, 1, "мягкий пинг уходит после окна");
    let sent = sessions.prompts.lock().unwrap().join("\n");
    assert!(
        sent.contains("the turn has finished without the status transition"),
        "общий lead штатной ветки: {sent}"
    );
    assert!(
        !sent.contains("Статус: fail") && !sent.contains("before this stage's first turn"),
        "доставленный вердикт не переобъявляется: {sent}"
    );
}

/// #2687 (срез 3): недоставляемый слоту коммент (Analys для Dev) — как
/// отсутствие события: общий lead, тело не цитируется, более старый
/// доставляемый вердикт вместо него не выбирается.
#[tokio::test]
async fn soft_ping_event_does_not_fall_back_past_undeliverable_comment() {
    let t = dev_task(474, "ses_dev_474");
    let sessions = FakeSessions {
        activity_ms: Some(PING_NOW - 25 * 60_000),
        idle_reply: true,
        ..FakeSessions::new()
    };
    let (u, _, sessions, prs) = fixture_usecase(
        vec![t.clone()],
        vec![
            cm(
                "verdict-474",
                crate::ports::CommentChannel::Test,
                PING_NOW - 23 * 60_000,
                "Статус: fail\nстарый вердикт",
            ),
            cm(
                "analys-474",
                crate::ports::CommentChannel::Analys,
                PING_NOW - 22 * 60_000,
                "чужая аналитика",
            ),
        ],
        Arc::new(MemState(Mutex::default())),
        Arc::new(PingClock),
        sessions,
    );
    super::tester_gate::set_head(&prs, Some("head474"));
    let cup = crate::pipeline::tick::CupGate {
        policy: plan(Mode::Live, 7).policy,
        active_now: 0,
    };
    let act = u
        .stall_ping_round(
            &board_plan(),
            &t,
            Slot::Dev,
            "ses_dev_474",
            true,
            16 * 60_000,
            PING_NOW,
            cup,
            Some(PING_NOW - 25 * 60_000),
        )
        .await
        .unwrap();
    assert!(matches!(
        act,
        crate::pipeline::stall_gates::StallAct::SoftPinged
    ));
    let sent = sessions.prompts.lock().unwrap().join("\n");
    assert!(
        sent.contains("the turn has finished without the status transition"),
        "общий lead без события: {sent}"
    );
    assert!(
        !sent.contains("Статус: fail") && !sent.contains("чужая аналитика"),
        "событие не названо: {sent}"
    );
}
