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
}

#[cfg(test)]
mod tests {
    use super::{TickWait, TickWakeup};
    use std::time::Duration;

    #[tokio::test]
    async fn fresh_wait_zero_is_timeout() {
        let wake = TickWakeup::new();
        assert_eq!(wake.wait(Duration::ZERO).await, TickWait::Timeout);
    }

    #[tokio::test]
    async fn signal_then_wait_zero_is_woken_once() {
        let wake = TickWakeup::new();
        wake.signal();
        assert_eq!(wake.wait(Duration::ZERO).await, TickWait::Woken);
        assert_eq!(wake.wait(Duration::ZERO).await, TickWait::Timeout);
    }

    #[tokio::test]
    async fn burst_of_signals_coalesces_to_one_woken() {
        let wake = TickWakeup::new();
        wake.signal();
        wake.signal();
        wake.signal();
        assert_eq!(wake.wait(Duration::ZERO).await, TickWait::Woken);
        assert_eq!(wake.wait(Duration::ZERO).await, TickWait::Timeout);
    }

    /// Пин последствия семантики TickWakeup для хвоста tick_loop
    /// (run → wait → сайдкары только на Timeout): запись сайдкара после
    /// wait оставляет pending ровно на один внеочередной проход без
    /// сайдкаров, далее Timeout. Проводка в main.rs этим пином не
    /// исполняется и не защищена — сверяется чтением tick_loop.
    #[tokio::test]
    async fn sidecar_write_yields_one_woken_pass_then_timeout() {
        let wake = TickWakeup::new();
        // Проход с таймерным исходом: tick_loop выполнил бы sidecar_ticks.
        assert_eq!(wake.wait(Duration::ZERO).await, TickWait::Timeout);
        wake.signal();
        // Ровно один внеочередной проход без круга сайдкаров.
        assert_eq!(wake.wait(Duration::ZERO).await, TickWait::Woken);
        // Далее тишина до таймера: горячего цикла нет.
        assert_eq!(wake.wait(Duration::ZERO).await, TickWait::Timeout);
    }

    #[tokio::test]
    async fn long_wait_returns_woken_after_delayed_signal() {
        let wake = TickWakeup::new();
        let delayed = wake.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            delayed.signal();
        });
        assert_eq!(wake.wait(Duration::from_secs(60)).await, TickWait::Woken);
    }
}
