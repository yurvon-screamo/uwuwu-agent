use super::state::PeakAbortCandidate;
use super::*;

impl TickUseCase {
    /// Пик-гашение идущего хода (#2206): abort, без delete и без снятия
    /// ячейки. Сессия остаётся живой — после окна тот же контекст
    /// продолжает стадию обычным wakeup'ом. Busy-жертва держала слот CUP,
    /// поэтому вычёт одного ровно соответствует прерванному ходу.
    /// Отказ abort — громкий event, повтор на следующем тике: прерванная
    /// сессия остаётся в скане busy до успеха.
    pub(crate) async fn peak_abort_pass(
        &self,
        victims: &[PeakAbortCandidate],
        preempts: &PreemptPool,
        active_now: &mut usize,
        out: &mut TickOutcome,
    ) {
        for victim in victims {
            match self
                .sessions
                .project(&victim.project)
                .abort_session(&victim.session)
                .await
            {
                Ok(()) => {
                    // Снять с погашенной сессии право CUP-преемпшена:
                    // повторный abort+delete в этом же тике недопустим.
                    preempts.drop_session(&victim.session);
                    *active_now = active_now.saturating_sub(1);
                    out.peak_aborts += 1;
                    tracing::info!(
                        event = "peak.abort_busy",
                        number = victim.number,
                        slot = naming::slot_key(victim.slot),
                        session = %victim.session,
                        "Пик: идущий ход GLM прерван — сессия и ячейка живы, новые ходы до конца окна гейтятся"
                    );
                    // #2742: жертва с пик-фолбэком не остаётся прерванной
                    // до конца окна (и не ждёт ручного продолжения) —
                    // сессия переключается на резервную модель и ход
                    // продолжается в том же контексте сейчас.
                    if let Some(fb) = &victim.fallback_model {
                        self.continue_peak_fallback(victim, fb, active_now).await;
                    }
                }
                Err(e) => {
                    out.actions_failed += 1;
                    tracing::warn!(
                        event = "peak.abort_failed",
                        number = victim.number,
                        slot = naming::slot_key(victim.slot),
                        session = %victim.session,
                        error = %e,
                        "Пик: abort не прошёл — ход повторится на следующем тике"
                    );
                }
            }
        }
    }

    /// Отдача слота при понижении приоритета (#1259): кандидат держится
    /// капом, в пуле есть busy-жертва строго ниже рангом → гасим её
    /// (abort+delete) и освобождаем слот на этом же тике. Возвращает
    /// true, если слот освобождён (кандидату нужен повторный гейт).
    /// Готовность кандидата ДО гашения: бюджетная проба (жертва зря не
    /// гибнет); кулдаун/луп-гард/гард «одна живая» уже пройдены выше по
    /// коду тика. Пик-окно сюда не доходит: DeferredPeak проверяется
    /// гейтом раньше CUP — не-high кандидаты жертв не гасят.
    /// Отказ гашения — громкий event, ретрай следующим тиком (тихого
    /// no-op нет: abort-first с фоллбеком в гейтвее, см. opencode.rs).
    pub(crate) async fn try_preempt(
        &self,
        board: &BoardPlan,
        task: &Task,
        ctx: &RowContext<'_>,
        active_now: &mut usize,
        out: &mut TickOutcome,
    ) -> bool {
        if !self.sessions.project(&board.project).spawn_allowed() {
            tracing::info!(
                event = "cup.preempt.budget_held",
                number = task.number(),
                "CUP: спавн-бюджет исчерпан — гашения нет (жертва зря не гибнет)"
            );
            return false;
        }
        let Some(victim) = ctx.preempts.take(task) else {
            // Причины пустого пула для разбора: fallback-режим (скана нет
            // — пул структурно пуст), в скане нет busy low/empty-строк,
            // либо ранги не строго ниже (жертвы-low заняты равным/
            // высшим кандидатом или уже изъяты этим тиком).
            tracing::info!(
                event = "cup.preempt.no_victim",
                number = task.number(),
                active = *active_now,
                "CUP: жертвы в пуле нет — слот не отдаётся"
            );
            return false;
        };
        self.preempt_kill(&victim, task, active_now, out).await
    }

    async fn preempt_kill(
        &self,
        victim: &PreemptCandidate,
        task: &Task,
        active_now: &mut usize,
        out: &mut TickOutcome,
    ) -> bool {
        let victim_gw = &victim.gw;
        let aborted = victim_gw.abort_session(&victim.session).await;
        let deleted = if aborted.is_ok() {
            victim_gw.delete_session(&victim.session).await
        } else {
            Err(UsecaseError::Session(
                "abort не прошёл — delete не вызывается".into(),
            ))
        };
        match (aborted, deleted) {
            (Ok(()), Ok(())) => {
                // Burn-down корректен: жертва попала в пул только из
                // busy-учёта фазы 2 (idle не держат кап и в пул не
                // попадают) — вычёт одного слота ровно соответствует
                // погашенной трате; сатуратинг страховка от рассинхрона
                // снапшота и счётчика (спавны тика поверх busy).
                *active_now = active_now.saturating_sub(1);
                out.preempts += 1;
                if victim.nonrow {
                    // Срез H (#2271): нестрочная жертва — ячейки нет,
                    // снимать нечего; событие отличает её в журнале.
                    tracing::info!(
                        event = "cup.preempt.nonrow",
                        waiter = task.number(),
                        victim_session = %victim.session,
                        "CUP: слот отдан гашением дример/крон-сессии (abort+delete)"
                    );
                    return true;
                }
                // Гашение — не смерть (#1412): слот отобран штатно, и
                // возврат жертвы не «спавн без прогресса». Сброс на месте
                // гашения: луп-гвард слота (иначе повторные гашения волной
                // дают 5 циклов → ложная «Респавн-петля»), кулдаун спавна
                // (возврат в очередь не ждёт 15 мин) и ячейка (мёртвый id
                // не остаётся — plain-путь подхватит строку по гейту).
                // Отказ записи на доску — краш-окно: строка остаётся со
                // старым id и деградирует к прежнему dead-respawn-пути.
                self.state
                    .clear_spawn_loop(&victim.board, victim.number, victim.slot);
                self.state
                    .clear_spawn_ms(&victim.board, victim.number, victim.slot);
                match self
                    .board
                    .clear_session(&victim.board, victim.number, victim.slot)
                    .await
                {
                    Ok(()) => {
                        tracing::info!(
                            event = "cup.preempt.cleared_cell",
                            victim = victim.number,
                            "Гашение — не смерть (#1412): ячейка снята, слот в очередь"
                        );
                    }
                    Err(e) => {
                        out.actions_failed += 1;
                        tracing::warn!(
                            event = "cup.preempt.clear_failed",
                            victim = victim.number,
                            error = %e,
                            "Гашение состоялось, снятие ячейки не удалось — строка обслужится dead-веткой (прежняя механика)"
                        );
                    }
                }
                tracing::info!(
                    event = "cup.preempt",
                    waiter = task.number(),
                    victim = victim.number,
                    victim_session = %victim.session,
                    "CUP: слот отдан — low-актив погашен (abort+delete), возобновление — возврат в очередь спавна с чистым счётчиком"
                );
                true
            }
            (abort_r, delete_r) => {
                out.actions_failed += 1;
                tracing::warn!(
                    event = "cup.preempt.failed",
                    waiter = task.number(),
                    victim = victim.number,
                    abort = ?abort_r.err(),
                    delete = ?delete_r.err(),
                    "CUP: гашение жертвы не удалось — кандидат остаётся held, ретрай следующим тиком"
                );
                false
            }
        }
    }
}
