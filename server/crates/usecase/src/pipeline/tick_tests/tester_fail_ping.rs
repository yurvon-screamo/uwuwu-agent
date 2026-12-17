//! Тестерские пины мягкого пинга fail-цикла (#2687): событие после
//! доставленного вердикта и недоставляемый новейший коммент без
//! fallback на более старый.

use super::fail_cycle::direct_ping_prompt;
use super::tester_fail_delivery::cm;
use super::*;

const PING_NOW: u64 = 100_000_000;

/// #2687: wakeup вердикта уже доставлен (активность дева новее вердикта) —
/// мягкий пинг не переобъявляет вердикт и не печатает отвергнутую фразу.
#[tokio::test]
async fn soft_ping_after_delivered_verdict_uses_common_lead() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_status_entry("B", 472, PING_NOW - 20 * 60_000);
    state.set_last_comment_id_for("B", 472, Slot::Dev, "ses_dev_472", "verdict-472");
    let sent = direct_ping_prompt(
        dev_task(472, "ses_dev_472"),
        vec![cm(
            "verdict-472",
            crate::ports::CommentChannel::Test,
            PING_NOW - 22 * 60_000,
            "Статус: fail\nвердикт",
        )],
        state,
        Some(PING_NOW - 16 * 60_000),
        Some("head472"),
    )
    .await;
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
    let older_test = cm(
        "verdict-474",
        crate::ports::CommentChannel::Test,
        PING_NOW - 23 * 60_000,
        "Статус: fail\nстарый вердикт",
    );
    let newer_analys = cm(
        "analys-474",
        crate::ports::CommentChannel::Analys,
        PING_NOW - 22 * 60_000,
        "чужая аналитика",
    );
    let state = Arc::new(MemState(Mutex::default()));
    let sent = direct_ping_prompt(
        dev_task(474, "ses_dev_474"),
        vec![older_test, newer_analys],
        state,
        Some(PING_NOW - 25 * 60_000),
        Some("head474"),
    )
    .await;
    for hidden in ["Статус: fail", "чужая аналитика"] {
        assert!(
            !sent.contains(hidden),
            "недоставляемый коммент не цитируется и не подменяется старым ({hidden}): {sent}"
        );
    }
    assert!(
        sent.contains("the turn has finished without the status transition"),
        "общий lead без события: {sent}"
    );
}
