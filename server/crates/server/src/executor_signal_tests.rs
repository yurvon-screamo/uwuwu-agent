//! Wiring-тесты сигнала деградации executor'а (#1312): политику
//! (порог/окно/анти-повтор) покрывают юниты pipeline/executor.rs,
//! тик-факт — tick_tests.rs; здесь — связка tick_loop → владелец:
//! Some-notify доставляет поимённый ТГ с лечением, сантропорог не
//! пускает тишину в send, сбой ТГ-отправки не роняет поток, off —
//! сигнала нет (лог-only, safe default).

use std::sync::{Arc, Mutex};

use uwuwu_usecase::bots::{TelegramGateway, TgUpdate};
use uwuwu_usecase::{
    ExecutorLoudness, IncidentLoudness, TaskBoardRepo, UsecaseError, UsecaseResult,
};

use super::{executor_unavailable_signal, post_transport_loss_comments, transport_loss_signal};

const MIN: u64 = 60_000;

#[tokio::test]
async fn work_loss_without_notify_reports_unnotified_and_keeps_cooldown() {
    let mut loudness = IncidentLoudness::new(1, 60 * MIN, 60 * MIN);

    assert!(
        transport_loss_signal(&None, &mut loudness, 0, 1, &[42]).await,
        "[notify] off — эпизод всё равно регистрируется (лог `loss.unnotified`)"
    );
    assert!(!transport_loss_signal(&None, &mut loudness, 10 * MIN, 1, &[43]).await);
}

#[tokio::test]
async fn loss_comment_is_posted_once_per_row_per_episode() {
    let board = Arc::new(crate::mockhub::MemoryHub::from_env()) as Arc<dyn TaskBoardRepo>;
    let mut commented = std::collections::HashSet::new();

    post_transport_loss_comments(&board, &[42, 42, 43], &mut commented).await;
    post_transport_loss_comments(&board, &[42, 43], &mut commented).await;

    assert_eq!(board.latest_comments(42).await.expect("comment").len(), 1);
    assert_eq!(board.latest_comments(43).await.expect("comment").len(), 1);
}

#[tokio::test]
async fn first_work_loss_signals_and_cooldown_holds_the_next_one() {
    let tg = Arc::new(FakeTg::new(false));
    let notify = Some((tg.clone() as Arc<dyn TelegramGateway>, 42));
    let mut loudness = IncidentLoudness::new(1, 60 * MIN, 60 * MIN);

    assert!(transport_loss_signal(&notify, &mut loudness, 0, 1, &[42]).await);
    assert!(
        !transport_loss_signal(&notify, &mut loudness, 10 * MIN, 2, &[43, 44]).await,
        "второй отказ эпизода — коммент на строке, но не второй TG"
    );

    let sent = tg.sent.lock().expect("lock");
    assert_eq!(sent.len(), 1, "один сигнал на эпизод");
    assert!(sent[0].1.contains("потеря работы"));
}

#[derive(Default)]
struct FakeTg {
    sent: Mutex<Vec<(i64, String)>>,
    fail: bool,
}

impl FakeTg {
    fn new(fail: bool) -> Self {
        Self {
            sent: Mutex::new(Vec::new()),
            fail,
        }
    }
}

#[async_trait::async_trait]
impl TelegramGateway for FakeTg {
    async fn get_updates(
        &self,
        _offset: Option<u64>,
        _timeout_sec: u64,
    ) -> UsecaseResult<Vec<TgUpdate>> {
        Ok(vec![])
    }

    async fn send_message(&self, chat_id: i64, text: &str) -> UsecaseResult<()> {
        if self.fail {
            return Err(UsecaseError::Telegram("sendMessage down".into()));
        }
        self.sent
            .lock()
            .expect("lock")
            .push((chat_id, text.to_string()));
        Ok(())
    }

    async fn download_file(&self, _file_id: &str) -> UsecaseResult<Vec<u8>> {
        Ok(vec![])
    }
}

#[tokio::test]
async fn threshold_failure_sends_named_alert_with_remedy() {
    let tg = Arc::new(FakeTg::new(false));
    let notify = Some((tg.clone() as Arc<dyn TelegramGateway>, 42));
    let mut incidents = ExecutorLoudness::new(3, 60 * MIN, 60 * MIN);
    incidents.register_failure("node-b", 0);
    incidents.register_failure("node-b", MIN);

    executor_unavailable_signal(&notify, &mut incidents, "node-b", 2 * MIN).await;

    let sent = tg.sent.lock().expect("lock");
    assert_eq!(sent.len(), 1, "порог достигнут — один сигнал");
    let (chat, text) = &sent[0];
    assert_eq!(*chat, 42, "чат владельца из [notify]");
    assert!(text.contains("node-b"), "сигнал называет виновника: {text}");
    assert!(
        text.contains("rathole"),
        "текст несёт лечение (рестарт rathole-клиента): {text}"
    );
}

#[tokio::test]
async fn below_threshold_sends_nothing() {
    let tg = Arc::new(FakeTg::new(false));
    let notify = Some((tg.clone() as Arc<dyn TelegramGateway>, 42));
    let mut incidents = ExecutorLoudness::new(3, 60 * MIN, 60 * MIN);
    incidents.register_failure("node-b", 0);

    executor_unavailable_signal(&notify, &mut incidents, "node-b", MIN).await;

    assert!(
        tg.sent.lock().expect("lock").is_empty(),
        "два отказа из трёх — владелец не пингуется"
    );
}

#[tokio::test]
async fn send_failure_is_contained_and_cooldown_holds() {
    let tg = Arc::new(FakeTg::new(true));
    let notify = Some((tg.clone() as Arc<dyn TelegramGateway>, 42));
    let mut incidents = ExecutorLoudness::new(3, 60 * MIN, 60 * MIN);
    incidents.register_failure("node-a", 0);
    incidents.register_failure("node-a", MIN);

    executor_unavailable_signal(&notify, &mut incidents, "node-a", 2 * MIN).await;
    executor_unavailable_signal(&notify, &mut incidents, "node-a", 3 * MIN).await;

    assert!(
        tg.sent.lock().expect("lock").is_empty(),
        "фейковый сбой отправки не дал записи, паники нет"
    );
}

#[tokio::test]
async fn notify_off_stays_log_only() {
    let mut incidents = ExecutorLoudness::new(3, 60 * MIN, 60 * MIN);
    incidents.register_failure("node-b", 0);
    incidents.register_failure("node-b", MIN);

    executor_unavailable_signal(&None, &mut incidents, "node-b", 2 * MIN).await;

    assert!(
        incidents.register_failure("node-b", 3 * MIN).is_none(),
        "сигнал ущёл в лог, cooldown держит анти-повтор — громкость жива"
    );
}

/// Лимитное окно (#1477): threshold 1 + cooldown ≥ окна — один сигнал на
/// окно исчерпания подписки (L2 ревью плана). Провайдер-специфичный
/// cooldown живёт в композиции (main.rs), тест читает [pipeline] ключи.
#[tokio::test]
async fn limit_window_signals_once_per_cooldown() {
    let tg = Arc::new(FakeTg::new(false));
    let notify = Some((tg.clone() as Arc<dyn TelegramGateway>, 42));
    let mut loudness = uwuwu_usecase::IncidentLoudness::new(
        uwuwu_usecase::runtime_values::limit_signal_threshold(),
        60 * MIN,
        uwuwu_usecase::runtime_values::limit_signal_cooldown_ms(),
    );

    super::limit_pause_signal(&notify, &mut loudness, 0, 3).await;
    assert_eq!(
        tg.sent.lock().unwrap().len(),
        1,
        "threshold 1: первая лимитная пауза окно сигналит"
    );
    super::limit_pause_signal(&notify, &mut loudness, 2 * MIN, 5).await;
    assert_eq!(
        tg.sent.lock().unwrap().len(),
        1,
        "повторные паузы в окне сигнал не дублируют"
    );
    super::limit_pause_signal(
        &notify,
        &mut loudness,
        uwuwu_usecase::runtime_values::limit_signal_cooldown_ms() - MIN,
        4,
    )
    .await;
    assert_eq!(tg.sent.lock().unwrap().len(), 1, "cooldown держит");
    super::limit_pause_signal(
        &notify,
        &mut loudness,
        uwuwu_usecase::runtime_values::limit_signal_cooldown_ms() + MIN,
        2,
    )
    .await;
    assert_eq!(
        tg.sent.lock().unwrap().len(),
        2,
        "новое окно после cooldown сигналит снова"
    );
}

/// Текст лимитного сигнала не называет провайдера (требование владельца:
/// привязка не жёсткая — смена провайдера не должна врать в сигнале).
#[tokio::test]
async fn limit_signal_text_is_provider_agnostic() {
    let tg = Arc::new(FakeTg::new(false));
    let notify = Some((tg.clone() as Arc<dyn TelegramGateway>, 42));
    let mut loudness = uwuwu_usecase::IncidentLoudness::new(
        uwuwu_usecase::runtime_values::limit_signal_threshold(),
        60 * MIN,
        60 * MIN,
    );
    super::limit_pause_signal(&notify, &mut loudness, 0, 1).await;
    let sent = tg.sent.lock().unwrap();
    let (chat_id, text) = sent.first().expect("сигнал доставлен");
    assert_eq!(*chat_id, 42, "получатель — из [notify]");
    assert!(
        !text.to_lowercase().contains("glm") && !text.contains("5h"),
        "сигнал без имени провайдера и без жёсткого окна: {text}"
    );
    assert!(text.contains("лимит квоты"), "суть сигнала сохранена");
}
