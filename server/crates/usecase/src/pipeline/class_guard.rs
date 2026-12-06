//! Гард классовой пары строки (#1933): `Direct` и `FactTrack` —
//! взаимоисключающие классы (инвариант create и `task_edit`), но владелец
//! ставит поля в UI доски, и серверная проверка записи их не видит.
//! Тик замечает пару на живой строке активной стадии: сначала объяснение
//! в комментарии (причина — то, что читает владелец), потом парковка в
//! Needs attention. Строка снимается с тика — укороченный контур не
//! стартует.

use crate::error::UsecaseResult;
use crate::ports::{StatusDelivery, TaskBoardRepo, TickStateStore};
use async_trait::async_trait;
use uwuwu_domain::{Status, Task};

/// Текст объяснения: его читает владелец. Комментарий — причина парковки,
/// поэтому он уходит первым: строка без объяснения не паркуется.
pub(crate) const CONFLICT_COMMENT: &str = "⚠️ Классы строки противоречат друг другу: `Direct` и \
     `FactTrack` стоят одновременно. Строка переведена в Needs attention, работа по ней не идёт. \
     Снимите один флаг в UI доски и верните строку в In Progress.";

/// Что гарду нужно от доски: объяснить и припарковать. Узкий шов вместо
/// всего `TaskBoardRepo` — гард не читает доску и не трогает ячейки строки.
#[async_trait]
pub(crate) trait ConflictSink: Send + Sync {
    async fn explain(&self, number: u64, text: &str) -> UsecaseResult<()>;
    async fn park(&self, number: u64) -> UsecaseResult<StatusDelivery>;
}

/// Боевой шов: доска тика плюс имя доски для статусной записи.
pub(crate) struct BoardSink<'a> {
    pub(crate) board: &'a dyn TaskBoardRepo,
    pub(crate) name: &'a str,
}

#[async_trait]
impl ConflictSink for BoardSink<'_> {
    async fn explain(&self, number: u64, text: &str) -> UsecaseResult<()> {
        self.board.post_comment(number, text).await.map(|_| ())
    }
    async fn park(&self, number: u64) -> UsecaseResult<StatusDelivery> {
        self.board
            .set_status(self.name, number, Status::NeedsAttention)
            .await
    }
}

/// Исход гарда для одной строки тика.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClassGuard {
    /// Пары нет — строка идёт обычным путём (маркер объяснения снят).
    Clear,
    /// Пара есть, объяснение доставлено, строка припаркована.
    Parked,
    /// Пара есть, статус не подтвердился свежим чтением (read-лаг):
    /// строка снимается с тика, парковка повторится следующим тиком.
    ParkedUnverified,
    /// Пара есть, статус-запись отказала: снимаем с тика, ретрай тиком.
    ParkFailed,
    /// Пара есть, объяснение не доставлено: строка обслуживается обычным
    /// путём (фриза нет), повтор следующим тиком.
    ExplainFailed,
}

/// Пара классов на живой строке активной стадии — гард в работу.
pub(crate) fn applies(task: &Task) -> bool {
    task.direct() && task.fact_track() && task.status().is_active()
}

/// Гард пары: объяснение один раз на эпизод, затем парковка.
/// Маркер объяснения живёт в state и снимается, когда пара ушла.
pub(crate) async fn run(
    sink: &dyn ConflictSink,
    state: &dyn TickStateStore,
    board_name: &str,
    task: &Task,
) -> UsecaseResult<ClassGuard> {
    let number = task.number();
    if !applies(task) {
        state.set_class_conflict_explained(board_name, number, false);
        return Ok(ClassGuard::Clear);
    }
    if !state.class_conflict_explained(board_name, number) {
        match sink.explain(number, CONFLICT_COMMENT).await {
            Ok(()) => state.set_class_conflict_explained(board_name, number, true),
            Err(error) => {
                tracing::warn!(
                    event = "row.classes_conflict_comment_failed",
                    number,
                    error = %error,
                    "Пара классов: объяснение не доставлено — повтор следующим тиком"
                );
                return Ok(ClassGuard::ExplainFailed);
            }
        }
    }
    tracing::warn!(
        event = "row.classes_conflict",
        number,
        status = %crate::naming::status_name(task.status()),
        "Пара классов Direct+FactTrack: строка уходит в Needs attention"
    );
    match sink.park(number).await {
        Ok(StatusDelivery::Confirmed { .. }) => Ok(ClassGuard::Parked),
        Ok(StatusDelivery::Unverified { reason }) => {
            tracing::warn!(
                event = "row.classes_conflict_unverified",
                number,
                reason = %reason,
                "Парковка пары не подтверждена свежим чтением — повтор следующим тиком"
            );
            Ok(ClassGuard::ParkedUnverified)
        }
        Err(error) => {
            tracing::warn!(
                event = "row.classes_conflict_park_failed",
                number,
                error = %error,
                "Парковка пары отказала — строка снята с тика, ретрай следующим тиком"
            );
            Ok(ClassGuard::ParkFailed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Шов-фейк: журнал вызовов плюс включаемые отказы.
    struct Sink {
        explain_fails: bool,
        park_fails: bool,
        delivery: StatusDelivery,
        log: Mutex<Vec<String>>,
    }

    impl Sink {
        fn new(delivery: StatusDelivery) -> Self {
            Self {
                explain_fails: false,
                park_fails: false,
                delivery,
                log: Mutex::default(),
            }
        }
        fn log(&self) -> Vec<String> {
            self.log.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl ConflictSink for Sink {
        async fn explain(&self, number: u64, _text: &str) -> UsecaseResult<()> {
            if self.explain_fails {
                return Err(crate::error::UsecaseError::Board("explain мок".into()));
            }
            self.log.lock().unwrap().push(format!("explain#{number}"));
            Ok(())
        }
        async fn park(&self, number: u64) -> UsecaseResult<StatusDelivery> {
            self.log.lock().unwrap().push(format!("park#{number}"));
            if self.park_fails {
                return Err(crate::error::UsecaseError::Board("park мок".into()));
            }
            Ok(self.delivery.clone())
        }
    }

    fn pair_task(status: Status) -> Task {
        let mut t = Task::new(7, "t".into(), status);
        t.set_direct(true);
        t.set_fact_track(true);
        t
    }

    fn confirmed() -> StatusDelivery {
        StatusDelivery::Confirmed {
            actual: "Needs attention".into(),
        }
    }

    fn state() -> crate::pipeline::tick_tests::MemState {
        crate::pipeline::tick_tests::MemState::empty()
    }

    #[tokio::test]
    async fn pair_is_explained_once_then_parked() {
        let sink = Sink::new(confirmed());
        let st = state();
        let t = pair_task(Status::InProgress);
        assert_eq!(run(&sink, &st, "b", &t).await.unwrap(), ClassGuard::Parked);
        // второй тик: пара та же — объяснение не повторяется, парковка идёт
        assert_eq!(run(&sink, &st, "b", &t).await.unwrap(), ClassGuard::Parked);
        assert_eq!(sink.log(), vec!["explain#7", "park#7", "park#7"]);
    }

    #[tokio::test]
    async fn unverified_park_is_reported_and_retried() {
        let sink = Sink::new(StatusDelivery::Unverified {
            reason: "read lag".into(),
        });
        let st = state();
        let t = pair_task(Status::ReviewResult);
        assert_eq!(
            run(&sink, &st, "b", &t).await.unwrap(),
            ClassGuard::ParkedUnverified
        );
        assert_eq!(sink.log(), vec!["explain#7", "park#7"]);
    }

    #[tokio::test]
    async fn park_failure_keeps_the_explanation_single() {
        let mut sink = Sink::new(confirmed());
        sink.park_fails = true;
        let st = state();
        let t = pair_task(Status::Design);
        assert_eq!(
            run(&sink, &st, "b", &t).await.unwrap(),
            ClassGuard::ParkFailed
        );
        assert_eq!(
            run(&sink, &st, "b", &t).await.unwrap(),
            ClassGuard::ParkFailed
        );
        assert_eq!(
            sink.log(),
            vec!["explain#7", "park#7", "park#7"],
            "второго объяснения нет"
        );
    }

    #[tokio::test]
    async fn explain_failure_leaves_the_row_free() {
        let mut sink = Sink::new(confirmed());
        sink.explain_fails = true;
        let st = state();
        let t = pair_task(Status::InProgress);
        assert_eq!(
            run(&sink, &st, "b", &t).await.unwrap(),
            ClassGuard::ExplainFailed
        );
        assert!(sink.log().is_empty(), "ни объяснения, ни парковки");
        assert!(
            !st.class_conflict_explained("b", 7),
            "маркер не записан — повтор следующим тиком"
        );
    }

    #[tokio::test]
    async fn single_flag_and_inactive_stage_are_not_guarded() {
        let sink = Sink::new(confirmed());
        let st = state();
        let mut direct = Task::new(8, "t".into(), Status::InProgress);
        direct.set_direct(true);
        assert_eq!(
            run(&sink, &st, "b", &direct).await.unwrap(),
            ClassGuard::Clear
        );
        // пара на строке вне активной стадии (очередь) — не гардится
        assert_eq!(
            run(&sink, &st, "b", &pair_task(Status::Todo))
                .await
                .unwrap(),
            ClassGuard::Clear
        );
        assert!(sink.log().is_empty(), "ни объяснения, ни парковки");
    }

    #[tokio::test]
    async fn marker_is_cleared_when_the_pair_is_gone() {
        let sink = Sink::new(confirmed());
        let st = state();
        let t = pair_task(Status::InProgress);
        assert_eq!(run(&sink, &st, "b", &t).await.unwrap(), ClassGuard::Parked);
        assert!(st.class_conflict_explained("b", 7));
        let plain = Task::new(7, "t".into(), Status::InProgress);
        assert_eq!(
            run(&sink, &st, "b", &plain).await.unwrap(),
            ClassGuard::Clear
        );
        assert!(
            !st.class_conflict_explained("b", 7),
            "пара ушла — маркер снят, новый эпизод объяснится"
        );
    }
}
