//! Сталл-проход строки: цепочка гейтов от reentry-маркера до действия.
//! tick.rs остаётся оркестратором.

use super::stall_gates::StallAct;
use super::tick::{BoardPlan, CupGate, TickOutcome, TickUseCase};
use crate::error::UsecaseResult;
use crate::naming;
use uwuwu_domain::{Slot, Task};

impl TickUseCase {
    /// Сталл-детект: stage-сессия жива, но молчит дольше crate::runtime_values::stall_silence_ms() —
    /// ход завершён без статусного перевода (паттерн #1151/#1135/#384).
    /// Пинг агенту → повтор → Needs attention. Будит через механизм
    /// wakeup (пинг = коммент, следующий тик доставит его сессии).
    /// Гейт капа нужен доставке пинга: мягкий пинг — запуск хода,
    /// гейтуется как будильник (#1313).
    pub(crate) async fn stall_pass(
        &self,
        board: &BoardPlan,
        task: &Task,
        cup: CupGate,
        out: &mut TickOutcome,
    ) -> UsecaseResult<StallAct> {
        // без слота или сессии на слоте сталл не определён — тихий пропуск
        let Some((slot, session)) = task
            .stage_slot()
            .and_then(|slot| task.session_of(slot).map(|s| (slot, s.to_string())))
        else {
            return Ok(StallAct::None);
        };
        // Re-entry маркер открыт (#1607, #1626): вход ждёт доставки
        // wakeup-путём (раунд-промпт/дельта) — мягкий пинг «переведи
        // статус» сюда не ходит: инструкция ложна для держателя входа.
        // Общий маркер ставят только Test/ревью-слоты — на чужой стадии
        // (Dev/Design) пропуск не действует, иначе открытый маркер
        // давил бы чужой сталл-детект после ухода строки из стадии входа.
        // Граница дева (#1993) — отдельная запись и только на слоте Dev.
        let waiting = if slot == Slot::Dev {
            self.state
                .dev_boundary(&board.board, task.number())
                .is_some()
        } else {
            (slot == Slot::Test || slot.is_review())
                && self
                    .state
                    .round_reentry_pending(&board.board, task.number())
        };
        if waiting {
            tracing::debug!(
                event = "stall.reentry_open",
                number = task.number(),
                slot = naming::slot_key(slot),
                "Сталл-пасс пропущен: вход доставляется wakeup-путём"
            );
            return Ok(StallAct::None);
        }
        // Открытый вопрос спрашивающего (#2007): ожидание ответа роли —
        // не тишина. Подавление до доставки обратной ноги (ответ/исход)
        // или терминального исхода; при выключенном механизме не
        // подавляем — иначе строка висит подавленной навсегда.
        if crate::runtime_values::questions_enabled() && self.state.asker_awaits(&session) {
            out.stall_question_pending += 1;
            tracing::debug!(
                event = "stall.question_pending",
                number = task.number(),
                slot = naming::slot_key(slot),
                session = %session,
                "Сталл-пасс пропущен: у держателя открыт вопрос роли"
            );
            return Ok(StallAct::QuestionPending);
        }
        // нет данных/ошибка чтения — не сталл (мёртвую сессию заберёт decide);
        // тишина короче мягкого порога — оба класса молчат, idle-пробу
        // (HTTP хвоста сообщений) не тратим на свежие строки
        let last_activity = match self
            .sessions
            .project(&board.project)
            .last_activity_ms(&session)
            .await
        {
            Ok(v) => v,
            // недостоверная проба (транспорт, окно гейт-заглушки #1160):
            // сталл-проход строки откладывается громко — эскалация и
            // запись каунтеров по ненадёжному вердикту недопустимы (#1281)
            Err(e) => {
                tracing::warn!(
                    event = "stall.activity_err",
                    number = task.number(),
                    error = %e,
                    "Сталл-проход отложен: проба активности исполнителя недостоверна"
                );
                return Ok(StallAct::ProbeFailed);
            }
        };
        // пустой журнал легитимной сессии — тишина 0, тихий пропуск
        let mut silence = last_activity
            .map(|ms| self.clock.now_ms().saturating_sub(ms))
            .unwrap_or(0);
        // Ранняя проба живых джобов (uwuwu#3009 срез 3): в начале прохода,
        // до мягкого порога и интервала раунда, один вызов за проход —
        // результат кэшируется и переиспользуется гейтом ниже. Подавляющая
        // проба пишет запись «последний живой джоб» молча: решение о
        // подавлении остаётся после компакция- и лимитного гейтов.
        // Err на ранней стадии молчит — warn остаётся в поздней ветке.
        let jobs_probe = self
            .sessions
            .project(&board.project)
            .background_busy(&session)
            .await;
        if let Ok(Some(age_ms)) = jobs_probe {
            if age_ms < crate::runtime_values::stall_job_horizon_ms() {
                self.state.mark_live_job_seen(
                    &board.board,
                    task.number(),
                    &session,
                    self.clock.now_ms(),
                );
            }
        }
        if silence < crate::runtime_values::stall_soft_silence_ms() {
            return Ok(StallAct::None);
        }
        let idle = self.session_idle(board, &session).await;
        let (gate, every, soft) = if idle {
            (
                crate::runtime_values::stall_soft_silence_ms(),
                crate::runtime_values::stall_soft_every_ms(),
                true,
            )
        } else {
            (
                crate::runtime_values::stall_silence_ms(),
                crate::runtime_values::stall_ping_every_ms(),
                false,
            )
        };
        if silence < gate {
            return Ok(StallAct::None);
        }
        // раунд = статус: смена статуса обнуляет счётчик пингов
        let (prev_status, last_ping, mut count) = self
            .state
            .stall_ping(&board.board, task.number())
            .map(|(st, ms, c)| (Some(st), ms, c))
            .unwrap_or((None, 0, 0));
        if prev_status != Some(task.status()) {
            count = 0;
        }
        // Раунд = вход в статус, не его имя (uwuwu#3009): возврат владельца
        // в тот же статус после парковки не меняет prev_status, но метка
        // последнего пинга старше входа — счётчик с нуля, иначе строка
        // паркуется сразу, без раунда пингов.
        if count > 0
            && self
                .state
                .status_entry_ms(&board.board, task.number())
                .is_some_and(|entered| last_ping < entered)
        {
            count = 0;
        }
        // Раунд сталла переживает рестарт (#1585, ветка А — санкция
        // владельца 24.11: «Рестарт не должен приводить к потерям»; сброс
        // `round_stale` снесён): счётчик и метка пинга остаются
        // действительными — сессия та же (мастер-сессия #1626), тишина та
        // же. Инвариант #1281 сохранён: эскалация требует пинга,
        // доставленного ТЕКУЩИМ процессом — сталый раунд (последний пинг
        // до boot) не эскалирует; доставляется один
        // бутстрап-пинг, дальше контур идёт обычным ходом (см.
        // stall_action).
        let stale_round = count > 0 && last_ping < self.boot_ms;
        let now = self.clock.now_ms();
        if count > 0 && now.saturating_sub(last_ping) < every {
            return Ok(StallAct::None);
        }
        // Компакция-гейт (#1857) — до лимитного гейта и пингов,
        // семантика — в доке compaction_gate.
        if let Some(act) = self.compaction_gate(board, task, &session, now, out).await {
            return Ok(act);
        }
        // Лимитный гейт (#1477): до пингов — см. quota_gate.
        if let Some(quota) = &self.quota {
            if let Some(act) = self.quota_gate(quota, slot, task, out).await {
                return Ok(act);
            }
        }
        // Живые фоновые джобы (#1823): running-джоб — сессия жива,
        // хотя сообщений нет (вид не фильтруется). Подавление только
        // моложе горизонта (crate::runtime_values::stall_job_horizon_ms()): вечный джоб идёт
        // прежней механикой (страховка потерянного хода ADR-044). Err пробы —
        // прежняя механика немедленно (проба — улучшение, не зависимость,
        // прецедент quota_gate #1477).
        match jobs_probe {
            Ok(Some(age_ms)) if age_ms < crate::runtime_values::stall_job_horizon_ms() => {
                tracing::info!(
                    event = "stall.live_job_suppressed",
                    number = task.number(),
                    job_age_min = age_ms / 60_000,
                    "Живой фоновый джоб: сталл-проход подавлен — сессия жива"
                );
                out.live_job_suppressed += 1;
                return Ok(StallAct::None);
            }
            // Память среза 3 (uwuwu#3009): действует только когда текущая
            // проба пуста. Тишина считается от конца последнего живого
            // джоба той же сессии; короче порога — пропуск по памяти.
            // Джоб старше горизонта и Err память не применяют.
            Ok(None) => {
                if let Some((record_session, seen_ms)) =
                    self.state.live_job_seen(&board.board, task.number())
                {
                    if record_session == session {
                        let base = last_activity.unwrap_or(0).max(seen_ms);
                        let effective_silence = now.saturating_sub(base);
                        if effective_silence < gate {
                            tracing::info!(
                                event = "stall.live_job_recent",
                                number = task.number(),
                                ended_min = now.saturating_sub(seen_ms) / 60_000,
                                "Пауза после живого джоба короче порога: сталл-проход пропущен по памяти"
                            );
                            out.live_job_recent += 1;
                            return Ok(StallAct::None);
                        }
                        silence = effective_silence;
                    }
                }
            }
            Ok(Some(_)) => {}
            Err(e) => {
                tracing::warn!(
                    event = "stall.jobs_probe_err",
                    number = task.number(),
                    error = %e,
                    "Проба живых джобов недоступна — сталл-механика живёт как раньше"
                );
            }
        }
        // Бутстрап-пинг сталого раунда (#1585 + инвариант #1281): раунд
        // пережил рестарт без сброса, но эскалация требует доставки в
        // этом процессе — один пинг, дальше контур идёт обычным ходом.
        if stale_round {
            return self
                .stall_ping_round(
                    board,
                    task,
                    slot,
                    &session,
                    soft,
                    silence,
                    now,
                    cup,
                    last_activity,
                )
                .await;
        }
        self.stall_action(
            board,
            task,
            slot,
            &session,
            soft,
            silence,
            count,
            now,
            cup,
            last_activity,
        )
        .await
    }
}
