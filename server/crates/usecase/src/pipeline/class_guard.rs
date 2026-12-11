//! Гард классовой пары строки (#1933, #2163): `Direct` и укороченная
//! глубина (`Depth` = lite/fast) — несовместимые классы (инвариант create
//! и `task_edit`), но владелец ставит поля в UI доски, и серверная проверка
//! записи их не видит.
//! Тик замечает пару на живой строке активной стадии: сначала объяснение
//! в комментарии (причина — то, что читает владелец), потом парковка в
//! Needs attention. Строка снимается с тика — укороченный контур не
//! стартует.

use crate::error::UsecaseResult;
use crate::pipeline::tick::TickOutcome;
use crate::ports::{StatusDelivery, TaskBoardRepo, TickStateStore};
use async_trait::async_trait;
use uwuwu_domain::{Status, Task};

/// Текст объяснения: его читает владелец. Комментарий — причина парковки,
/// поэтому он уходит первым; «уводит» вместо «переведена»: запись статуса
/// может отказать, и тик повторит её следующим ходом.
pub(crate) const CONFLICT_COMMENT: &str = "⚠️ Классы строки противоречат друг другу: `Direct` и \
     укороченная глубина `Depth` (lite/fast) стоят одновременно. Строку уводит в Needs attention — \
     работа по ней не идёт. Поставьте `Depth=full` или снимите `Direct` в UI доски и верните \
     строку в In Progress.";

/// Что гарду нужно от доски: ключ (имя доски для state и статуса),
/// объяснение и парковка. Узкий шов вместо всего `TaskBoardRepo` — гард
/// не читает доску и не трогает ячейки строки.
#[async_trait]
pub(crate) trait ConflictSink: Send + Sync {
    fn board(&self) -> &str;
    async fn explain(&self, number: u64, text: &str) -> UsecaseResult<()>;
    async fn park(&self, number: u64) -> UsecaseResult<StatusDelivery>;
}

/// Боевой шов: доска тика плюс имя доски (ключ state и статусной записи).
pub(crate) struct BoardSink<'a> {
    pub(crate) board: &'a dyn TaskBoardRepo,
    pub(crate) name: &'a str,
}

#[async_trait]
impl ConflictSink for BoardSink<'_> {
    fn board(&self) -> &str {
        self.name
    }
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
    /// Пары нет — строка идёт обычным путём (маркер эпизода снят).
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

/// Пара классов на живой строке активной стадии — гард в работу (#2163:
/// direct × не-Полная глубина; было direct × fact_track #1933).
pub(crate) fn applies(task: &Task) -> bool {
    task.direct() && task.depth().is_short() && task.status().is_active()
}

/// Точка вызова из тика: один исход для оркестратора, счётчики — здесь.
/// true — строку снимаем с тика: парковка состоялась, не подтвердилась
/// свежим чтением или отказала запись статуса (ретрай следующим тиком).
/// false — строка идёт обычным путём: пары нет либо объяснение не
/// доставлено (фриза нет, повтор следующим тиком).
pub(crate) async fn guard_row(
    sink: &dyn ConflictSink,
    state: &dyn TickStateStore,
    task: &Task,
    out: &mut TickOutcome,
) -> bool {
    match run(sink, state, task).await {
        ClassGuard::Clear => false,
        ClassGuard::Parked | ClassGuard::ParkedUnverified => {
            out.classes_conflict += 1;
            true
        }
        ClassGuard::ParkFailed => {
            out.actions_failed += 1;
            true
        }
        ClassGuard::ExplainFailed => {
            out.actions_failed += 1;
            false
        }
    }
}

/// Гард пары: объяснение один раз на эпизод, затем парковка. Маркер
/// эпизода живёт в state и снимается, когда строка вне активной стадии
/// (в том числе после парковки): возврат строки с той же парой — новый
/// эпизод и новое объяснение.
pub(crate) async fn run(
    sink: &dyn ConflictSink,
    state: &dyn TickStateStore,
    task: &Task,
) -> ClassGuard {
    let number = task.number();
    if !applies(task) {
        state.set_class_conflict_explained(sink.board(), number, false);
        return ClassGuard::Clear;
    }
    if !state.class_conflict_explained(sink.board(), number) {
        match sink.explain(number, CONFLICT_COMMENT).await {
            Ok(()) => state.set_class_conflict_explained(sink.board(), number, true),
            Err(error) => {
                tracing::warn!(
                    event = "row.classes_conflict_comment_failed",
                    number,
                    error = %error,
                    "Пара классов: объяснение не доставлено — повтор следующим тиком"
                );
                return ClassGuard::ExplainFailed;
            }
        }
    }
    tracing::warn!(
        event = "row.classes_conflict",
        number,
        status = %crate::naming::status_name(task.status()),
        "Пара классов Direct+укороченная глубина: строка уходит в Needs attention"
    );
    match sink.park(number).await {
        Ok(StatusDelivery::Confirmed { .. }) => ClassGuard::Parked,
        Ok(StatusDelivery::Unverified { reason }) => {
            tracing::warn!(
                event = "row.classes_conflict_unverified",
                number,
                reason = %reason,
                "Парковка пары не подтверждена свежим чтением — повтор следующим тиком"
            );
            ClassGuard::ParkedUnverified
        }
        Err(error) => {
            tracing::warn!(
                event = "row.classes_conflict_park_failed",
                number,
                error = %error,
                "Парковка пары отказала — строка снята с тика, ретрай следующим тиком"
            );
            ClassGuard::ParkFailed
        }
    }
}
