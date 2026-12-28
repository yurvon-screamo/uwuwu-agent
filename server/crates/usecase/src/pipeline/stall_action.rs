//! Действие сталл-раунда: мягкий пинг/автопинг, эскалация владельцу.

use super::stall_gates::{StallAct, TurnBoundDecision, TurnBoundKey, TurnReturnRecord};
use super::tick::{BoardPlan, CupGate, TickUseCase, MAX_TURN_RETURNS};
use crate::error::UsecaseResult;
use crate::naming;
use crate::ports::{Liveness, TurnProbe};
use uwuwu_domain::{Agent, Priority, Slot, Status, Task};

/// Мягкий пинг учит тому же вызову, что и спавн-промпт: проект доски и
/// форма Code Mode — иначе агент чужой доски повторяет отказ по проекту.
pub(crate) fn soft_ping_prompt(
    board: &BoardPlan,
    number: u64,
    status: Status,
    slot: Slot,
    no_holder_turn: bool,
) -> String {
    // #2016: после окна ожидания пинг всё равно уходит, но не обвиняет
    // держателя в незавершённом ходе, которого в этом раунде не было.
    let lead = if no_holder_turn {
        "the status changed before this stage's first turn — read the task feed before the transition"
    } else {
        "the turn has finished without the status transition"
    };
    // #2148: имя текущего статуса и явное «не закрывающий» — повтор того же
    // статуса больше не выглядит исполнением контракта хода. Таблицы
    // закрывающих статусов остаются в дефах агентов, сервер их не дублирует.
    // #2271 срез E: дев в In Progress пингуется по имени действия —
    // «реализуй план из тела», закрытие хода — статус Result review,
    // а не абстрактный <next stage>.
    let action = if slot == Slot::Dev && status == Status::InProgress {
        "You are the implementer (Slot::Dev): implement the plan in the task body; \
         when code, PR and self-check are ready, close the turn with status «Result review». "
    } else {
        ""
    };
    format!(
        "⏰ Soft ping: {lead} — row #{number} is at status «{status}»; that status is not a closing transition. \
         {action}\
         Close the transaction per the turn contract: \
         tools.uwuwu.task_edit({{number: {number}, project: \"{project}\", status: <next stage>}}) \
         or ask the owner in a comment + Needs attention, or ask another role of this task \
         (tools.uwuwu.task_ask) and await the wakeup. \
         After an owner reply, fix the reply in the body and pass \
         owner_answer with the source status when clearing Needs attention, with your \
         session (echo $OPENCODE_SESSION_ID) in the same task_edit call — a factory call \
         with owner_answer but no valid session is refused before the mutation (#2789); \
         the server itself posts the reply verbatim as the owner's comment in the \
         user channel; do not post your own copy. If the receipt reports NOT \
         relayed, post the owner word yourself.",
        project = board.project,
        status = naming::status_name(status),
    )
}

impl TickUseCase {
    /// Действие сталл-раунда (сталые раунды сюда не доходят — бутстрап
    /// выше, #1585/#1281): эскалация владельцу (пинги исчерпаны),
    /// мягкий пинг прямым промптом (ход завершён) или классический
    /// коммент-автопинг (ход, возможно, идёт).
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn stall_action(
        &self,
        board: &BoardPlan,
        task: &Task,
        slot: Slot,
        session: &str,
        soft: bool,
        silence: u64,
        count: u32,
        now: u64,
        cup: CupGate,
        last_activity: Option<u64>,
    ) -> UsecaseResult<StallAct> {
        if count < crate::runtime_values::stall_max_pings() {
            return self
                .stall_ping_round(
                    board,
                    task,
                    slot,
                    session,
                    soft,
                    silence,
                    now,
                    cup,
                    last_activity,
                )
                .await;
        }
        // Проба живости В МОМЕНТ эскалации (#1281, различение причин):
        // вердикт должен быть достоверным, подпись — действенной.
        // Unknown — проба недостоверна: отказ (повтор на следующем тике);
        // Dead — сессия потеряна: парковка не выполняется, dead-детект
        // wakeup-пути респавнит строку на следующем тике (ADR-107),
        // класс «сессия потеряна» живёт в комменте респавн-петли.
        match self
            .sessions
            .project(&board.project)
            .liveness(session)
            .await
        {
            Liveness::Alive => {}
            Liveness::Unknown => {
                tracing::warn!(
                    event = "stall.escalation_probe_unknown",
                    number = task.number(),
                    "Эскалация отложена: проба живости недостоверна"
                );
                return Ok(StallAct::ProbeFailed);
            }
            Liveness::Dead => {
                tracing::warn!(
                    event = "stall.escalation_session_lost",
                    number = task.number(),
                    "Эскалация отменена: сессия потеряна — строку заберёт dead-детект"
                );
                return Ok(StallAct::None);
            }
        }
        self.escalation_after_alive(board, task, slot, session, silence, count, now)
            .await
    }

    /// Хвост эскалации после живой пробы сессии (#2793): проба хода,
    /// граница эпизода, возврат в стадию или парковка.
    #[allow(clippy::too_many_arguments)]
    async fn escalation_after_alive(
        &self,
        board: &BoardPlan,
        task: &Task,
        slot: Slot,
        session: &str,
        silence: u64,
        count: u32,
        now: u64,
    ) -> UsecaseResult<StallAct> {
        // Проба терминального хода (#2793): сессия жива, но ход мог
        // оборваться (рестарты serve) или завершиться транзиентным
        // отказом провайдера и сам не продолжится. Проба недостоверна
        // (Err) — эскалация отложена, как Unknown выше.
        let Ok(probe) = self.escalation_turn_probe(board, task, slot, session).await else {
            return Ok(StallAct::ProbeFailed);
        };
        // Граница эпизода (#2793): ключ (доска, номер, слот, статус);
        // та же смерть или count >= MAX — парковка (turn_bound_step).
        let decision = self.turn_bound_context(board, task, slot, &probe);
        if let (Some(p), Some(delivery)) = (probe.as_ref(), decision.next_delivery) {
            if p.returnable_turn() {
                return self
                    .return_dead_turn(
                        board,
                        task,
                        slot,
                        p,
                        decision.key,
                        delivery,
                        decision.episode_entry_ms,
                    )
                    .await;
            }
        }
        let act = self
            .park_escalated_row(
                board,
                task,
                slot,
                silence,
                count,
                now,
                &probe,
                decision.bound_deliveries,
            )
            .await?;
        // Запись границы снимается ТОЛЬКО после успешной парковки
        // (#2793 ревью Common-1): отказ set_status/коммента оставляет
        // запись целой — следующий тик паркует повторно, а не раздаёт
        // возвраты с нуля.
        self.turn_returns.lock().unwrap().remove(&decision.key);
        Ok(act)
    }

    /// Проба терминального хода на эскалации (#2793): транспортный Err
    /// логируется здесь; вызывающий трактует Err как ProbeFailed
    /// эскалации (отказ, повтор на следующем тике).
    async fn escalation_turn_probe(
        &self,
        board: &BoardPlan,
        task: &Task,
        slot: Slot,
        session: &str,
    ) -> UsecaseResult<Option<TurnProbe>> {
        match self
            .sessions
            .project(&board.project)
            .last_turn_probe(session)
            .await
        {
            Ok(probe) => Ok(probe),
            Err(e) => {
                tracing::warn!(
                    event = "stall.escalation_turn_probe_failed",
                    number = task.number(),
                    slot = naming::slot_key(slot),
                    error = %e,
                    "Эскалация отложена: проба хода недостоверна"
                );
                Err(e)
            }
        }
    }

    /// Контекст границы эпизода (#2793): ключ (доска, номер, slot_key,
    /// status_name), вход в статус и шаг карты одним вызовом.
    fn turn_bound_context(
        &self,
        board: &BoardPlan,
        task: &Task,
        slot: Slot,
        probe: &Option<TurnProbe>,
    ) -> TurnBoundDecision {
        let key = (
            board.board.clone(),
            task.number(),
            naming::slot_key(slot).to_string(),
            naming::status_name(task.status()).to_string(),
        );
        let episode_entry_ms = self
            .state
            .status_entry_ms(&board.board, task.number())
            .unwrap_or(0);
        let (bound_deliveries, next_delivery) = self.turn_bound_step(&key, probe, episode_entry_ms);
        TurnBoundDecision {
            key,
            bound_deliveries,
            next_delivery,
            episode_entry_ms,
        }
    }

    /// Шаг границы эпизода (#2793) под локом: (доставки для подписи
    /// парковки, номер следующей разрешённой доставки). Запись здесь
    /// НЕ снимается: снятие — только после успешной парковки в
    /// `escalation_after_alive` (ревью Common-1 — отказ `set_status` не должен
    /// терять границу). Смена входа в статус (цикл статусов через тот
    /// же статус) обнуляет эпизод; ключи того же слота с иным
    /// статусом чистятся.
    fn turn_bound_step(
        &self,
        key: &(String, u64, String, String),
        probe: &Option<TurnProbe>,
        episode_entry_ms: u64,
    ) -> (Option<u32>, Option<u32>) {
        let mut bound_deliveries: Option<u32> = None;
        let mut next_delivery: Option<u32> = None;
        let mut map = self.turn_returns.lock().unwrap();
        map.retain(|k, _| !(k.0 == key.0 && k.1 == key.1 && k.2 == key.2 && k.3 != key.3));
        if let Some(p) = probe.as_ref().filter(|p| p.returnable_turn()) {
            let rec = map.entry(key.clone()).or_default();
            if rec.episode_entry_ms != episode_entry_ms {
                *rec = TurnReturnRecord {
                    episode_entry_ms,
                    ..TurnReturnRecord::default()
                };
            }
            let same_death =
                p.death_created_ms.is_some() && rec.handled_death_created_ms == p.death_created_ms;
            if same_death || rec.count >= MAX_TURN_RETURNS {
                bound_deliveries = Some(rec.count);
            } else {
                next_delivery = Some(rec.count + 1);
            }
        }
        (bound_deliveries, next_delivery)
    }

    /// Парковка эскалации владельцу (#1281, подпись — действенный
    /// diagnose-сигнал): класс ЛЮБОЙ наблюдаемой ошибки хода
    /// (включая superseded и idle-only, #2793) суффиксом; граница
    /// исчерпана — с числом доставок в эпизоде.
    #[allow(clippy::too_many_arguments)]
    async fn park_escalated_row(
        &self,
        board: &BoardPlan,
        task: &Task,
        slot: Slot,
        silence: u64,
        count: u32,
        now: u64,
        probe: &Option<TurnProbe>,
        bound_deliveries: Option<u32>,
    ) -> UsecaseResult<StallAct> {
        // пинги исчерпаны, сессия жива и молчит — мяч владельцу
        tracing::warn!(
            event = "stall.escalated",
            number = task.number(),
            silence_min = silence / 60_000,
            round_pings = count,
            "Сталл: агент молчит при живой сессии после раунда автопингов"
        );
        let mut suffix = String::new();
        if let Some(err) = probe.as_ref().and_then(|p| p.error.as_ref()) {
            suffix.push_str(&format!(" Last turn error: {}.", err.kind_label()));
        }
        if let Some(deliveries) = bound_deliveries {
            suffix.push_str(&format!(
                " Automatic turn returns delivered in this episode: {deliveries}."
            ));
        }
        self.board
            .set_status(&board.board, task.number(), Status::NeedsAttention)
            .await?;
        self.board
            .post_comment(
                task.number(),
                &format!(
                    "⚠︎ Stall detect: the `{}` stage session has been silent for {} min \
                     with the session alive — the agent is not completing the status \
                     transaction (executor probe: alive; auto-pings in the round: {count}). \
                     The row is in Needs attention, owner's triage.{suffix}",
                    naming::slot_key(slot),
                    silence / 60_000
                ),
            )
            .await?;
        self.state
            .mark_stall_ping(&board.board, task.number(), task.status(), now);
        Ok(StallAct::Flagged)
    }

    /// Возврат мёртвого/транзиентно отказавшего хода в стадию (#2793,
    /// правило владельца 11.12.2026): коммент-причина с инструкцией
    /// продолжения, сброс раунда сталла, запись границы — только после
    /// успешной публикации (отказ публикации — Err наружу, граница не
    /// двигается). Доставка — wakeup следующего тика в ту же сессию.
    #[allow(clippy::too_many_arguments)]
    async fn return_dead_turn(
        &self,
        board: &BoardPlan,
        task: &Task,
        slot: Slot,
        probe: &TurnProbe,
        key: TurnBoundKey,
        delivery: u32,
        episode_entry_ms: u64,
    ) -> UsecaseResult<StallAct> {
        let error = probe
            .error
            .as_ref()
            .expect("returnable_turn гарантирует ошибку пробы");
        // Пустой kind нормализуется аксессором (#2793 ревью Low-2/3):
        // классификатор достижим по статусу/сообщению без kind.
        let kind = error.kind_label();
        tracing::warn!(
            event = "stall.turn_returned",
            number = task.number(),
            slot = naming::slot_key(slot),
            error_kind = kind,
            idle_outcome = probe.idle_outcome.as_deref().unwrap_or("none"),
            delivery,
            "Мёртвый ход возвращён в стадию комментарием вместо парковки владельцу"
        );
        self.board
            .post_comment(
                task.number(),
                &format!(
                    "⚠︎ Stall detect: the last turn of the `{}` stage session was \
                     interrupted or ended with a transient provider failure \
                     (error kind: {}) and will not resume on its own. The row stays \
                     at status «{}»; the stall round is reset and the turn is \
                     returned to the stage without owner triage (automatic turn \
                     return {delivery} of {MAX_TURN_RETURNS}). \
                     Continue the task from where you stopped; check the result \
                     of your last completed action before repeating it; close the \
                     turn with the status transition.",
                    naming::slot_key(slot),
                    kind,
                    naming::status_name(task.status()),
                ),
            )
            .await?;
        self.state.clear_stall(&board.board, task.number());
        self.turn_returns.lock().unwrap().insert(
            key,
            TurnReturnRecord {
                handled_death_created_ms: probe.death_created_ms,
                count: delivery,
                episode_entry_ms,
            },
        );
        Ok(StallAct::TurnReturned)
    }

    /// Один раунд пинга: мягкий — прямым промптом в сессию (мгновенное
    /// пробуждение, без обхода через коммент), классический — комментом.
    /// Мягкий пинг — запуск хода: при полном капе держится без mark
    /// (доставка ретраится следующим тиком), классический — коммент без
    /// гейта (ход стартует только гейтованным будильником) (#1313).
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn stall_ping_round(
        &self,
        board: &BoardPlan,
        task: &Task,
        slot: Slot,
        session: &str,
        soft: bool,
        silence: u64,
        now: u64,
        cup: CupGate,
        last_activity: Option<u64>,
    ) -> UsecaseResult<StallAct> {
        if soft {
            // #2016: раунд мог открыться сменой статуса другой стадией, а не
            // ходом держателя — активность старше входа в статус означает,
            // что держателю в нём ещё ничего не доставлялось. Окно ожидания
            // ограничено порогом мягкого пинга: сторож не отключается
            // бессрочно, а после окна пинг уходит с честной формулировкой.
            let mut no_holder_turn = false;
            if let (Some(entered), Some(active)) = (
                self.state.status_entry_ms(&board.board, task.number()),
                last_activity,
            ) {
                if active < entered {
                    if now.saturating_sub(entered) < crate::runtime_values::stall_soft_silence_ms()
                    {
                        tracing::info!(
                            event = "stall.soft_ping_held_no_turn",
                            number = task.number(),
                            slot = naming::slot_key(slot),
                            "Мягкий пинг отложен: в раунде держателю ещё не было доставки"
                        );
                        return Ok(StallAct::None);
                    }
                    no_holder_turn = true;
                }
            }
            // #2206: мягкий пинг — запуск хода, как будильник и респавн.
            // Пик держит не-high только этапов целевого провайдера;
            // high обходит окно везде, кроме ревьюер-стадий.
            let model = self.stage_model(slot, task);
            let policy = crate::spawn_models::peak_policy_for_model(
                cup.policy,
                &model,
                self.models.peak_provider(),
            );
            if policy.peak.holds(self.clock.utc_minute())
                && (task.priority() != Priority::High
                    || !crate::spawn_models::peak_high_bypass(slot))
            {
                tracing::info!(
                    event = "stall.soft_ping_held_peak",
                    number = task.number(),
                    slot = naming::slot_key(slot),
                    "Мягкий пинг отложен: пик-окно целевого провайдера"
                );
                return Ok(StallAct::Deferred);
            }
            if cup.full() {
                tracing::info!(
                    event = "stall.soft_ping_held_cup",
                    number = task.number(),
                    active = cup.active_now,
                    cap = cup.policy.cup,
                    // мягкий пинг достижим только при сессии на слоте
                    // стадии — тир продолжений всегда
                    tier = "continuation",
                    "Мягкий пинг отложен: CUP cap — запуск хода ждёт слот"
                );
                return Ok(StallAct::Deferred);
            }
            // Та же актуализация модели, что на wakeup (#1923): мягкий
            // пинг тоже запускает ход в живой сессии стадии. Цель —
            // пик-резолв (#3296): High-bypass доставляет в окно, но на
            // фолбэк-модели алиаса, когда она задана.
            let in_peak = policy.peak.holds(self.clock.utc_minute());
            let model = self
                .models
                .peak_model_for_stage(slot, task.complexity(), in_peak);
            self.actualize_session_model(board, task.number(), session, &model, task.direct())
                .await?;
            let gw = self.sessions.project(&board.project);
            // пин агента слота перед ходом (#1300) — как на будильнике
            if let Some(agent) = Agent::of_slot(slot) {
                gw.switch_agent(session, agent).await?;
            }
            gw.prompt(
                session,
                &soft_ping_prompt(board, task.number(), task.status(), slot, no_holder_turn),
            )
            .await?;
            self.state
                .mark_stall_ping(&board.board, task.number(), task.status(), now);
            tracing::info!(
                event = "stall.soft_pinged",
                number = task.number(),
                slot = naming::slot_key(slot),
                silence_min = silence / 60_000,
                "Мягкий пинг: ход завершён без транзакции"
            );
            return Ok(StallAct::SoftPinged);
        }
        tracing::info!(
            event = "stall.ping",
            number = task.number(),
            silence_min = silence / 60_000,
            "Сталл: автопинг зависшей стадии"
        );
        self.board
            .post_comment(
                task.number(),
                &format!(
                    "⏰ Stall auto-ping: the `{}` stage session has been silent for {} min at status \
                     {:?} — the turn seems to have finished without the status transition. Close \
                     the transaction: set the status per the pipeline canon (or keep working \
                     until the status transition is done).",
                    naming::slot_key(slot),
                    silence / 60_000,
                    task.status()
                ),
            )
            .await?;
        self.state
            .mark_stall_ping(&board.board, task.number(), task.status(), now);
        Ok(StallAct::Pinged)
    }
}
