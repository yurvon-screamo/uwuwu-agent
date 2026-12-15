//! Событийный wakeup тиклупа (#2348, follow-up #1531 С5): успешный коммит
//! мутации доски будит конвейер без ожидания poll_sec. Wakeup — подсказка,
//! не очередь: состояние живёт в PG, poll_sec остаётся backstop-таймером,
//! пропажа permit при рестарте мутацию не теряет.

use super::{current_actor, PostgresBoard};
use crate::db;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;
use uwuwu_usecase::UsecaseResult;

/// Исход ожидания тиклупа: сигнал мутации или истёкший таймер.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickWait {
    Woken,
    Timeout,
}

/// Канальный сигнал «доска изменилась» внутри процесса сервера: серия
/// сигналов коалесцит в один `Woken` (один pending-флаг).
#[derive(Clone, Default)]
pub struct TickWakeup {
    pending: Arc<Mutex<bool>>,
    /// Отдельный след мутаций стадии аналитики (#2609): сайдкары тика
    /// (аналитик/ревью аналитики/дример) по общему сигналу голодали —
    /// любая запись любого актора сбрасывала их окно poll_sec. Теперь
    /// только записи в аналитику будят сайдкары promptly, а общий
    /// elaps-гарант в tick_loop не даёт им голодать от чужого трафика.
    analys_pending: Arc<Mutex<bool>>,
    notify: Arc<Notify>,
}

impl TickWakeup {
    pub fn new() -> Self {
        Self::default()
    }

    /// Запомнить сигнал и разбудить текущего слушателя, если он уже ждёт.
    pub fn signal(&self) {
        *self.pending.lock().expect("mutex TickWakeup") = true;
        self.notify.notify_one();
    }

    /// Мутация стадии аналитики (#2609): общий сигнал плюс analys-след —
    /// tick_loop по нему сразу гоняет сайдкары следующим проходом.
    pub fn signal_analys(&self) {
        *self.pending.lock().expect("mutex TickWakeup") = true;
        *self.analys_pending.lock().expect("mutex TickWakeup analys") = true;
        self.notify.notify_one();
    }

    /// Забрать analys-след: `true` ровно один раз на серию сигналов.
    pub fn take_analys_pending(&self) -> bool {
        let mut flag = self.analys_pending.lock().expect("mutex TickWakeup analys");
        std::mem::replace(&mut *flag, false)
    }

    /// Ждать сигнал до `dur`: pending-first проверка до `select` и после
    /// пробуждения делает `wait(0)` детерминированным — после сигнала
    /// всегда `Woken`, без него всегда `Timeout`. Будущий `notified`
    /// регистрируется (`enable`) до проверки pending, поэтому permit
    /// между проверкой и `select` не теряется.
    pub async fn wait(&self, dur: Duration) -> TickWait {
        let deadline = tokio::time::Instant::now() + dur;
        let mut notified = Box::pin(self.notify.notified());
        notified.as_mut().enable();
        loop {
            {
                let mut pending = self.pending.lock().expect("mutex TickWakeup");
                if *pending {
                    *pending = false;
                    return TickWait::Woken;
                }
            }
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => return TickWait::Timeout,
                _ = &mut notified => {}
            }
        }
    }
}

impl PostgresBoard {
    /// Подключить общий с доской TickWakeup тиклупа (проводка в main:
    /// доска и тиклуп делят один инстанс; у свежей доски — свой).
    pub fn with_wakeup(mut self, wake: TickWakeup) -> Self {
        self.wake = wake;
        self
    }

    /// Сигнал после коммита мутации; собственные мутации тиклупа (актор
    /// `tick` из scoped_actor в tick_loop) проход не будят — иначе проход,
    /// всегда пишущий строку, крутился бы без poll_sec.
    pub(crate) fn wake(&self) {
        if current_actor() == "tick" {
            return;
        }
        self.wake.signal();
    }

    /// Коммит записи плюс сигнал строго после успешного коммита:
    /// сигнал до коммита невозможен конструкцией.
    pub(crate) async fn commit_wake(
        &self,
        tx: deadpool_postgres::Transaction<'_>,
    ) -> UsecaseResult<()> {
        tx.commit().await.map_err(db::map_err)?;
        self.wake();
        Ok(())
    }

    /// Сигнал мутации стадии аналитики (#2609): тот же tick-guard, что у
    /// общего `wake`, плюс analys-след для гейта сайдкаров.
    pub(crate) fn wake_analys(&self) {
        if current_actor() == "tick" {
            return;
        }
        self.wake.signal_analys();
    }

    /// Коммит плюс сигнал по классификации мутации: `analys=true` —
    /// запись касается стадии аналитики (см. места вызовов).
    pub(crate) async fn commit_wake_analys(
        &self,
        tx: deadpool_postgres::Transaction<'_>,
        analys: bool,
    ) -> UsecaseResult<()> {
        tx.commit().await.map_err(db::map_err)?;
        if analys {
            self.wake_analys();
        } else {
            self.wake();
        }
        Ok(())
    }
}

/// Имя статуса принадлежит стадии аналитики (волна + её ревью).
pub(crate) fn status_is_analys(name: &str) -> bool {
    matches!(name, "Analys" | "Review Analys")
}

impl PostgresBoard {
    /// Статус строки внутри уже открытой транзакции — для классификации
    /// поздно не бывает: запрос до коммита видит мутацию той же tx.
    /// Ошибка чтения — не отказ записи: классификация false (общий wake).
    pub(crate) async fn row_is_analys(
        &self,
        tx: &deadpool_postgres::Transaction<'_>,
        number: u64,
    ) -> bool {
        tx.query_opt(
            "SELECT status FROM tasks WHERE number = $1",
            &[&(number as i64)],
        )
        .await
        .ok()
        .flatten()
        .map(|row| status_is_analys(&row.get::<_, String>("status")))
        .unwrap_or(false)
    }
}


#[cfg(test)]
#[path = "wakeup_tests.rs"]
mod tests;
