//! Действие сталл-раунда: мягкий пинг/автопинг, эскалация владельцу.

use super::actions::{tail_after_seen, wakeup_delivers_to};
use super::stall_gates::StallAct;
use super::tick::{BoardPlan, CupGate, TickUseCase};
use crate::error::UsecaseResult;
use crate::naming;
use crate::ports::{CommentChannel, Liveness};
use uwuwu_domain::{Agent, Priority, Slot, Status, Task};

/// Событие мягкого пинга (#2687): новейший доставляемый коммент, который
/// держатель ходами ещё не видел, плюс HEAD ветки на момент пинга.
pub(crate) struct SoftPingEvent {
    channel: CommentChannel,
    actor_kind: String,
    id: String,
    headline: String,
    head: Option<String>,
}

/// Строка-событие коммента (#2687): строка вердикта «Статус: …» из тела —
/// канон отчёта тестера (шаг 7 `agents/tester.md`); нет такой строки —
/// первая непустая строка тела.
fn event_headline(body: &str) -> String {
    let line = body
        .lines()
        .find(|l| l.trim_start().starts_with("Статус:"))
        .or_else(|| body.lines().find(|l| !l.trim().is_empty()))
        .unwrap_or("");
    line.trim().chars().take(300).collect()
}

/// Мягкий пинг учит тому же вызову, что и спавн-промпт: проект доски и
/// форма Code Mode — иначе агент чужой доски повторяет отказ по проекту.
pub(crate) fn soft_ping_prompt(
    board: &BoardPlan,
    number: u64,
    status: Status,
    slot: Slot,
    no_holder_turn: bool,
    event: Option<&SoftPingEvent>,
) -> String {
    // #2016: после окна ожидания пинг всё равно уходит, но не обвиняет
    // держателя в незавершённом ходе, которого в этом раунде не было.
    // #2687: названное событие заменяет общий lead целиком — фраза
    // «before this stage's first turn» в ветке с событием не печатается
    // (она вводила держателя в заблуждение на повторном заходе стадии);
    // общий lead остаётся только без события.
    let lead = match event {
        Some(event) => {
            let channel = naming::channel_name(event.channel);
            let actor = if event.actor_kind.is_empty() {
                String::new()
            } else {
                format!(", {}", event.actor_kind)
            };
            let head = match &event.head {
                Some(head) => format!("HEAD ветки: {head}"),
                None => "HEAD unknown".to_string(),
            };
            format!(
                "since your last turn a new comment arrived (канал {channel}{actor}, \
                 комментарий {}): «{}»; {head} — read the task feed before the \
                 transition; полный текст — task_get(…, comments_channel: \"{channel}\")",
                event.id, event.headline,
            )
        }
        None if no_holder_turn => {
            "the status changed before this stage's first turn — read the task feed before the transition".to_string()
        }
        None => "the turn has finished without the status transition".to_string(),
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
         After an owner reply, fix it verbatim in the body/thread and pass \
         owner_answer with the source status when clearing Needs attention.",
        project = board.project,
        status = naming::status_name(status),
    )
}

impl TickUseCase {
    /// Выборка события мягкого пинга (#2687 срез 3): новейший коммент после
    /// последней активности держателя (вердикт тестера публикуется ДО
    /// перевода статуса, поэтому окно — от активности, не от входа), не
    /// свой (`slice_self_echo`), не addressed, не системный пост (автопинги
    /// и дайджесты гейта событием не являются). Без активности — хвост
    /// после seen-курсора слота и сессии. Выбранный коммент проверяется
    /// тем же `wakeup_delivers_to`, что и будильник: недоставляемый —
    /// отсутствие события (общий lead), более старый не выбирается.
    /// Отказ чтения комментов — None (ping не блокируется); HEAD берётся
    /// существующей пробой (`head_sha_of`), None там — «HEAD unknown».
    async fn ping_event_of(
        &self,
        board: &BoardPlan,
        task: &Task,
        slot: Slot,
        session: &str,
        last_activity: Option<u64>,
    ) -> Option<SoftPingEvent> {
        let comments = match self.board.latest_comments(task.number()).await {
            Ok(comments) => comments,
            Err(e) => {
                tracing::warn!(
                    event = "stall.ping_event_read_failed",
                    number = task.number(),
                    error = %e,
                    "Событие пинга недоступно: чтение комментариев упало — общий lead"
                );
                return None;
            }
        };
        let spawned_at = self.state.last_spawn_ms(&board.board, task.number(), slot);
        let window = match last_activity {
            Some(at) => comments
                .into_iter()
                .filter(|c| c.created_ms > at)
                .collect::<Vec<_>>(),
            None => {
                let seen =
                    self.state
                        .last_comment_id_for(&board.board, task.number(), slot, session);
                tail_after_seen(comments, seen.as_deref(), spawned_at)
            }
        };
        let foreign = self.slice_self_echo(task.number(), &window, last_activity, spawned_at);
        let candidate = foreign.into_iter().rfind(|c| {
            !self
                .state
                .addressed_comment(&board.board, task.number(), &c.id)
                && c.channel != CommentChannel::System
        })?;
        if !wakeup_delivers_to(candidate.channel, slot) {
            return None;
        }
        let head = self.head_sha_of(board, task).await;
        Some(SoftPingEvent {
            channel: candidate.channel,
            actor_kind: candidate.actor_kind.clone(),
            id: candidate.id.clone(),
            headline: event_headline(&candidate.body),
            head,
        })
    }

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
        // пинги исчерпаны, сессия жива и молчит — мяч владельцу
        tracing::warn!(
            event = "stall.escalated",
            number = task.number(),
            silence_min = silence / 60_000,
            round_pings = count,
            "Сталл: агент молчит при живой сессии после раунда автопингов"
        );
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
                     The row is in Needs attention, owner's triage.",
                    naming::slot_key(slot),
                    silence / 60_000
                ),
            )
            .await?;
        self.state
            .mark_stall_ping(&board.board, task.number(), task.status(), now);
        Ok(StallAct::Flagged)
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
            // пинг тоже запускает ход в живой сессии стадии.
            self.actualize_session_model(board, task.number(), session, &model)
                .await?;
            let gw = self.sessions.project(&board.project);
            // пин агента слота перед ходом (#1300) — как на будильнике
            if let Some(agent) = Agent::of_slot(slot) {
                gw.switch_agent(session, agent).await?;
            }
            // Событие и HEAD — только на фактической отправке, после гейтов:
            // удержанный пинг чтения не тратит (#2687).
            let event = self
                .ping_event_of(board, task, slot, session, last_activity)
                .await;
            gw.prompt(
                session,
                &soft_ping_prompt(
                    board,
                    task.number(),
                    task.status(),
                    slot,
                    no_holder_turn,
                    event.as_ref(),
                ),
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
