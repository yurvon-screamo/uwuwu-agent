//! Фолбэк живой сессии по терминальному 429 хода (#2786): промпт отдаёт
//! 200 сразу (очередь), отказ модели виден в журнале сессии — assistant
//! finish=error класса rate-limit; проход переводит на фолбэк и продолжает ход.
//! Superseded-сигнал (#3024): терминальный usage-отказ уже не последний —
//! сессию вручную/автоматически продолжили на фолбэке; глубокая проба
//! (`last_turn_probe`, скан хвоста) всё ещё видит отказ, и проба ставит/
//! продлевает hold, чтобы актуализация не вернула сессию на мёртвую основную.

use super::actions::WakeAct;
use super::tick::{BoardPlan, TickUseCase};
use crate::error::UsecaseResult;
use crate::naming;
use crate::ports::{AssistantReply, TurnError};
use uwuwu_domain::{Agent, Slot, SpawnModel, SpawnPolicy, Task};

/// Удержание фолбэка после терминального 429 хода (#2786).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimitFallback {
    /// created_ms обработанного отказа (анти-повтор) и срок удержания (ms).
    pub handled_ms: u64,
    pub until_ms: u64,
}

/// TTL удержания фолбэка: раз в 30 мин пробуем основную модель.
pub(crate) const RATE_LIMIT_FALLBACK_TTL_MS: u64 = 30 * 60_000;

fn key(board: &str, number: u64, slot: Slot) -> (String, u64, String) {
    (
        board.to_string(),
        number,
        naming::slot_key(slot).to_string(),
    )
}

fn continuation_prompt(number: u64) -> String {
    format!(
        "Лимит провайдера основной модели (HTTP 429): ход прерван, модель \
         переключена на резервную. Продолжи задачу #{} с места остановки по \
         контексту выше; если последнее действие уже выполнено — проверь его \
         результат и продолжай со следующего шага.",
        number
    )
}

impl TickUseCase {
    /// Терминальный 429 хода → фолбэк алиаса и continuation в ту же
    /// сессию (#2786). Some(Woke) — ход продолжен на фолбэке;
    /// Some(Deferred) — CUP полон; None — сигнала нет / обработан / нет фолбэка.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn recover_rate_limited_turn(
        &self,
        board: &BoardPlan,
        policy: SpawnPolicy,
        task: &Task,
        slot: Slot,
        session: &str,
        global_active: usize,
        fallback_model: Option<&SpawnModel>,
    ) -> UsecaseResult<Option<WakeAct>> {
        let reply = match self
            .sessions
            .project(&board.project)
            .last_assistant_reply(session)
            .await
        {
            Ok(Some(reply)) => reply,
            Ok(None) => return Ok(None),
            Err(e) => {
                tracing::debug!(event = "rate_limit.probe_failed", number = task.number(),
                    slot = naming::slot_key(slot), error = %e, "Проба журнала не удалась");
                return Ok(None);
            }
        };
        // Concurrency-429 (#2875) сюда не попадает: его долечивает
        // sticky-retry, модель не свитчим. Unknown-429 без сигнатуры
        // по-прежнему уходит в фолбэк (консервативно, #2786).
        // Нет терминальной ошибки последним ответом — сигнал мог стать
        // superseded (сессию уже продолжили вручную на фолбэке, #3024):
        // глубокая проба хвоста решает, ставить ли hold.
        let terminal = reply.error.as_ref().filter(|err| {
            reply.is_latest && err.is_rate_limited() && !err.is_concurrency_limited()
        });
        let Some(err) = terminal else {
            return self
                .hold_if_superseded_usage(board, task, slot, session, &reply, fallback_model)
                .await;
        };
        let Some(fb) = fallback_model else {
            if err.is_usage_limited() && self.usage_hold_deferred(task, slot, err, reply.created_ms)
            {
                return Ok(Some(WakeAct::Deferred));
            }
            return Ok(None);
        };
        let failed_on_fallback = reply
            .model
            .as_ref()
            .is_some_and(|m| m.provider() == fb.model.provider() && m.id() == fb.model.id());
        let now_ms = self.clock.now_ms();
        let entry_key = key(&board.board, task.number(), slot);
        if failed_on_fallback {
            // Резерв тоже отказал: фолбэка дальше нет — фиксируем и не лупим.
            if self.note_fallback_failure(entry_key, reply.created_ms, now_ms) {
                tracing::warn!(event = "wakeup.rate_limit_fallback_failed",
                    number = task.number(), slot = naming::slot_key(slot),
                    fallback = %format!("{}/{}", fb.model.provider(), fb.model.id()),
                    error_type = %err.kind,
                    "429 хода уже на фолбэк-модели — переключения дальше нет");
            }
            return Ok(None);
        }
        if self
            .rate_limit_fallbacks
            .lock()
            .expect("rate limit fallbacks")
            .get(&entry_key)
            .is_some_and(|e| e.handled_ms == reply.created_ms)
        {
            return Ok(None);
        }
        if global_active >= policy.cup {
            tracing::info!(
                event = "wakeup.rate_limit_held_cup",
                number = task.number(),
                slot = naming::slot_key(slot),
                active = global_active,
                cap = policy.cup,
                "429 хода: continuation отложен CUP-капом"
            );
            return Ok(Some(WakeAct::Deferred));
        }
        self.switch_and_continue(board, task, slot, session, &reply, fb, err)
            .await?;
        self.rate_limit_fallbacks
            .lock()
            .expect("rate limit fallbacks")
            .insert(
                entry_key,
                RateLimitFallback {
                    handled_ms: reply.created_ms,
                    until_ms: now_ms + RATE_LIMIT_FALLBACK_TTL_MS,
                },
            );
        self.state.clear_lost_session(&board.board, task.number());
        Ok(Some(WakeAct::Woke))
    }

    /// Hold без фолбэка (#3025): свежий терминальный usage-отказ моложе
    /// TTL — wakeup откладывается без пинга в известном лимите (прецедент
    /// foilcap#3023: wakeup-промпт ревьюверу на smart умер тем же 1308).
    /// Старше TTL — false: пробная попытка идёт обычным путём, при новом
    /// отказе окно меряется от его created_ms.
    fn usage_hold_deferred(
        &self,
        task: &Task,
        slot: Slot,
        err: &TurnError,
        failed_created_ms: u64,
    ) -> bool {
        let age_ms = self.clock.now_ms().saturating_sub(failed_created_ms);
        if age_ms >= RATE_LIMIT_FALLBACK_TTL_MS {
            return false;
        }
        tracing::info!(event = "wakeup.rate_limit_held",
            number = task.number(), slot = naming::slot_key(slot),
            error_type = %err.kind, error_status = err.status,
            failed_age_ms = age_ms,
            "429 хода usage-класса без фолбэка: wakeup отложен, лимитная сессия не пингуется (#3025)");
        true
    }

    /// Superseded usage-сигнал (#3024): последний ход сессии уже идёт на
    /// фолбэк-модели алиаса (ручной свитч владельца или прежний recovery),
    /// а терминальный usage-отказ основной ещё виден глубокой пробой
    /// хвоста. Ставим/продлеваем hold: актуализация целит фолбэк, ход не
    /// перебивается обратно на мёртвую основную. Continuation не шлём —
    /// сессия уже продолжена; на основной после superseded не держим
    /// (успешный ретрай там = лимит окна прошёл).
    async fn hold_if_superseded_usage(
        &self,
        board: &BoardPlan,
        task: &Task,
        slot: Slot,
        session: &str,
        reply: &AssistantReply,
        fallback_model: Option<&SpawnModel>,
    ) -> UsecaseResult<Option<WakeAct>> {
        let Some(fb) = fallback_model else {
            return Ok(None);
        };
        let on_fallback = reply
            .model
            .as_ref()
            .is_some_and(|m| m.provider() == fb.model.provider() && m.id() == fb.model.id());
        if !on_fallback {
            return Ok(None);
        }
        let probe = match self
            .sessions
            .project(&board.project)
            .last_turn_probe(session)
            .await
        {
            Ok(Some(probe)) => probe,
            _ => return Ok(None),
        };
        let Some(err) = probe.error.as_ref() else {
            return Ok(None);
        };
        if !probe.superseded || !err.is_usage_limited() {
            return Ok(None);
        }
        let now_ms = self.clock.now_ms();
        let entry_key = key(&board.board, task.number(), slot);
        let handled_ms = probe.death_created_ms.unwrap_or_default();
        let mut map = self
            .rate_limit_fallbacks
            .lock()
            .expect("rate limit fallbacks");
        let entry = map.entry(entry_key).or_insert(RateLimitFallback {
            handled_ms,
            until_ms: now_ms,
        });
        entry.handled_ms = handled_ms;
        entry.until_ms = now_ms + RATE_LIMIT_FALLBACK_TTL_MS;
        tracing::info!(event = "wakeup.rate_limit_fallback_held",
            number = task.number(), slot = naming::slot_key(slot),
            fallback = %format!("{}/{}", fb.model.provider(), fb.model.id()),
            error_created_ms = handled_ms,
            "Superseded usage-отказ в журнале, сессия на фолбэке: hold продлён, модель не перебиваем на основную (#3024)");
        Ok(None)
    }

    /// Фиксация отказа уже на фолбэк-модели (#2817): true — нужен warn
    /// (первый отказ на пустой карте или новый терминальный ответ),
    /// false — тот же ответ уже обработан (анти-луп).
    fn note_fallback_failure(
        &self,
        entry_key: (String, u64, String),
        created_ms: u64,
        now_ms: u64,
    ) -> bool {
        use std::collections::hash_map::Entry;
        let mut map = self
            .rate_limit_fallbacks
            .lock()
            .expect("rate limit fallbacks");
        match map.entry(entry_key) {
            Entry::Vacant(vacant) => {
                vacant.insert(RateLimitFallback {
                    handled_ms: created_ms,
                    until_ms: now_ms + RATE_LIMIT_FALLBACK_TTL_MS,
                });
                true
            }
            Entry::Occupied(mut occupied) => {
                let entry = occupied.get_mut();
                if entry.handled_ms == created_ms {
                    return false;
                }
                entry.handled_ms = created_ms;
                entry.until_ms = now_ms + RATE_LIMIT_FALLBACK_TTL_MS;
                true
            }
        }
    }

    /// Switch на фолбэк + пин агента + continuation-промпт в ту же сессию.
    #[allow(clippy::too_many_arguments)]
    async fn switch_and_continue(
        &self,
        board: &BoardPlan,
        task: &Task,
        slot: Slot,
        session: &str,
        reply: &AssistantReply,
        fb: &SpawnModel,
        err: &TurnError,
    ) -> UsecaseResult<()> {
        let gateway = self.sessions.project(&board.project);
        gateway.switch_model(session, fb.clone()).await?;
        tracing::info!(event = "wakeup.rate_limit_fallback", number = task.number(),
            slot = naming::slot_key(slot),
            failed = %reply.model.as_ref()
                .map(|m| format!("{}/{}", m.provider(), m.id()))
                .unwrap_or_else(|| "unknown".into()),
            fallback = %format!("{}/{}", fb.model.provider(), fb.model.id()),
            error_type = %err.kind, error_status = err.status,
            "429 хода: сессия переводится на фолбэк-модель алиаса");
        if let Some(agent) = Agent::of_slot(slot) {
            gateway.switch_agent(session, agent).await?;
        }
        gateway
            .prompt(session, &continuation_prompt(task.number()))
            .await?;
        tracing::info!(event = "wakeup.rate_limit_continued", number = task.number(),
            slot = naming::slot_key(slot), session = %session,
            fallback = %format!("{}/{}", fb.model.provider(), fb.model.id()),
            "429 хода: ход продолжен на фолбэк-модели в том же контексте");
        Ok(())
    }

    /// Холд фолбэка по streak-порогу доставки (#3170): запись та же,
    /// что у журнального пути (#2786), поэтому `journal_fallback_active`
    /// держит цель на резервной модели до TTL и после сброса streak
    /// успешной доставкой — без пинг-понга свитчей туда-обратно.
    /// `handled_ms = 0` у новой записи: анти-повтор журнального пути
    /// сравнивает его с created_ms реального терминального ответа.
    pub(crate) fn hold_rate_limit_fallback(
        &self,
        board: &str,
        number: u64,
        slot: Slot,
        now_ms: u64,
    ) {
        use std::collections::hash_map::Entry;
        let mut map = self
            .rate_limit_fallbacks
            .lock()
            .expect("rate limit fallbacks");
        match map.entry(key(board, number, slot)) {
            Entry::Vacant(vacant) => {
                vacant.insert(RateLimitFallback {
                    handled_ms: 0,
                    until_ms: now_ms + RATE_LIMIT_FALLBACK_TTL_MS,
                });
            }
            Entry::Occupied(mut occupied) => {
                occupied.get_mut().until_ms = now_ms + RATE_LIMIT_FALLBACK_TTL_MS;
            }
        }
    }

    /// Активен ли удерживаемый фолбэк: цель актуализации модели — фолбэк.
    /// Истёкший TTL снимает запись (следующий тик пробует основную).
    pub(crate) fn journal_fallback_active(
        &self,
        board: &str,
        number: u64,
        slot: Slot,
        now_ms: u64,
    ) -> bool {
        let entry_key = key(board, number, slot);
        let mut map = self
            .rate_limit_fallbacks
            .lock()
            .expect("rate limit fallbacks");
        match map.get(&entry_key) {
            Some(e) if now_ms < e.until_ms => true,
            Some(_) => {
                map.remove(&entry_key);
                false
            }
            None => false,
        }
    }
}
