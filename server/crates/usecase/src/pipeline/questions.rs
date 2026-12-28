//! Проход вопросов агентов (#2007): обе ноги доставки — вопрос в сессию
//! роли и ответ/исход спрашивающему. Гейты и шаги повторяют будильник:
//! актуализация модели по слоту и сложности, пин агента, пик-политика,
//! CUP, idle-проба. Порядок доставки — по маркерам входа стадии-владельца
//! (как `stall_pass`): вопрос не опережает стадийную доставку.

use std::collections::HashMap;

use super::tick::{BoardPlan, Mode, TickOutcome, TickPlan, TickUseCase};
use crate::error::{UsecaseError, UsecaseResult};
use crate::naming;
use crate::ports::{AgentSessionGateway, Liveness};
use crate::spawn_models::peak_policy_for_model;
use crate::tasks::questions::{QuestionRecord, QuestionStateWire};
use uwuwu_domain::{Priority, Slot, UnansweredReason};

/// Маркер промпта-вопроса: по нему мок-стенд отвечает `task_answer`.
/// Не содержит маркеров стадий (пин `stage_markers_are_unambiguous`).
pub const QUESTION_PROMPT_MARKER: &str = "Question q-";

/// Держатель стадии: одна сессия может вести несколько строк (мастер-
/// сессия) — слоты собираются списком, дефер срабатывает по любой
/// заблокированной строке (план r7, Low-2).
#[derive(Debug, Clone, Default)]
pub(crate) struct StageHolder {
    pub(crate) slots: Vec<Slot>,
    /// Доставка входа/переход ещё не отработаны хотя бы на одной из
    /// строк сессии: вопрос/ответ деферится до следующего тика.
    pub(crate) blocked: bool,
}

impl StageHolder {
    pub(crate) fn add(&mut self, slot: Slot, blocked: bool) {
        if !self.slots.contains(&slot) {
            self.slots.push(slot);
        }
        self.blocked |= blocked;
    }

    pub(crate) fn holds(&self, slot: Slot) -> bool {
        self.slots.contains(&slot)
    }
}

/// Контекст прохода: план тика, карта держателей, общий счётчик слота и
/// outcome. Один вход обеих ног — порог параметров и общий счётчик.
struct Pass<'a> {
    plan: &'a TickPlan,
    holders: &'a HashMap<String, StageHolder>,
    active_now: &'a mut usize,
    out: &'a mut TickOutcome,
}

/// Нога прохода: прямой вопрос и обратный ответ считают разные счётчики и
/// пишут разные события, но правило порядка у них общее.
#[derive(Clone, Copy)]
enum Leg {
    Ask,
    Answer,
}

/// Гейт прохода: механизм включён и тик живой (probe-тик промптов не шлёт).
pub(crate) fn pass_active(enabled: bool, mode: Mode) -> bool {
    enabled && mode == Mode::Live
}

/// Промпт-вопрос роли: текст вопроса + контракт ответа + сохранение хода.
/// Образец ответа несёт session адресата литералом (#2682): `answer`
/// требует валидный `session`, а сессия доставки известна вызывающему.
pub fn question_prompt(
    project: &str,
    number: u64,
    record: &QuestionRecord,
    text: &str,
    target_session: &str,
) -> String {
    let role = record.role().map(|r| r.wire()).unwrap_or(&record.role);
    format!(
        "Question {qid} to your role {role} on task #{number} (project {project}):\n\n\
         {text}\n\n\
         Answer with tools.uwuwu.task_answer({{number: {number}, project: \"{project}\", \
         qid: \"{qid}\", session: \"{target_session}\", text: …}}). Your stage contract is unchanged: if you hold this row's \
         stage, close your transaction as usual; if you do not, do not transition the row.",
        qid = record.qid
    )
}

/// Промпт возврата ответа спрашивающему.
pub fn answer_prompt(project: &str, number: u64, record: &QuestionRecord, text: &str) -> String {
    let role = record.role().map(|r| r.wire()).unwrap_or(&record.role);
    format!(
        "Answer to your question {qid} on #{number} from role {role} (project {project}):\n\n\
         {text}\n\n\
         The question is closed. Your stage contract is unchanged.",
        qid = record.qid
    )
}

/// Промпт исхода «ответа нет»: причина + рецепт (свежее прочтение/владелец).
pub fn unanswered_prompt(
    project: &str,
    number: u64,
    record: &QuestionRecord,
    reason: &str,
) -> String {
    format!(
        "No answer for {qid} on #{number} ({reason}). Answer it with a fresh read \
         (tools.uwuwu.task_answer({{number: {number}, project: \"{project}\", qid: \"{qid}\", \
         by: \"fresh-read\", session: \"{asker}\", text: …}})) or escalate to the owner (Needs attention).",
        qid = record.qid,
        asker = record.asker_session
    )
}

/// Текст вопроса из тела коммента-носителя: инструкция ответа — не часть
/// вопроса, промпт несёт свой контракт.
fn question_body(body: &str) -> String {
    // Инструкция ответа дописывается хвостом: режем последнее вхождение,
    // иначе текст вопроса агента с такой же строкой обрезался бы (#2007).
    match body.rfind("\n\n_Ответ:") {
        Some(pos) => body[..pos].trim().to_string(),
        None => body.trim().to_string(),
    }
}

impl TickUseCase {
    /// Проход вопросов: обе ноги, изоляция по записи (сбой одной не морозит
    /// тик). Зовётся после union-скана и до обхода строк: слот берётся из
    /// общего `active_now` и уступает стадийной доставке по правилу порядка.
    pub(crate) async fn question_pass(
        &self,
        plan: &TickPlan,
        holders: &HashMap<String, StageHolder>,
        active_now: &mut usize,
        out: &mut TickOutcome,
    ) {
        if !pass_active(crate::runtime_values::questions_enabled(), plan.mode) {
            return;
        }
        let mut ctx = Pass {
            plan,
            holders,
            active_now,
            out,
        };
        for (board_name, number, mut record) in self.state.open_questions() {
            let Some(bp) = plan.boards.iter().find(|b| b.board == board_name) else {
                continue;
            };
            self.expire_if_due(&board_name, number, &mut record, ctx.out);
            if let Err(e) = self.question_leg(&mut ctx, bp, number, &mut record).await {
                tracing::warn!(
                    event = "question.pass_failed",
                    board = %board_name,
                    number,
                    qid = %record.qid,
                    error = %e,
                    "Шаг прохода вопросов отказал — остальные записи идут"
                );
                ctx.out.actions_failed += 1;
            }
            if let Err(e) = self.answer_leg(&mut ctx, bp, number, &mut record).await {
                tracing::warn!(
                    event = "question.answer_pass_failed",
                    board = %board_name,
                    number,
                    qid = %record.qid,
                    error = %e,
                    "Обратная нога вопроса отказала — остальные записи идут"
                );
                ctx.out.actions_failed += 1;
            }
        }
    }

    /// Нога вопроса: доставка промпта в сессию роли. Вход — запись,
    /// карта держателей, общий счётчик слота и outcome тика (qlty-порог
    /// параметров, прецедент `stall_action`).
    async fn question_leg(
        &self,
        ctx: &mut Pass<'_>,
        bp: &BoardPlan,
        number: u64,
        record: &mut QuestionRecord,
    ) -> UsecaseResult<()> {
        if !matches!(record.state, QuestionStateWire::Queued { .. }) {
            return Ok(());
        }
        let Some(role) = record.role() else {
            return Ok(());
        };
        let Some(target) = record.target().map(str::to_string) else {
            return Ok(());
        };
        let gateway = self.sessions.project(&bp.project);
        match gateway.liveness(&target).await {
            Liveness::Dead => {
                let now = self.clock.now_ms();
                // Условный переход: ответ роли, пришедший в окне проб,
                // не перетирается исходом «цель мертва» (#2007, Low-1).
                let qid = record.qid.clone();
                let updated = self.state.mutate_question(
                    &bp.board,
                    number,
                    &qid,
                    Box::new(move |fresh| {
                        let next = fresh
                            .state()
                            .unanswered(UnansweredReason::TargetGone, now)?;
                        fresh.set_state(next);
                        Ok(())
                    }),
                );
                let Ok(Some(fresh)) = updated else {
                    return Ok(());
                };
                *record = fresh;
                ctx.out.questions_unanswered += 1;
                tracing::warn!(
                    event = "question.target_gone",
                    number,
                    qid = %record.qid,
                    target = %target,
                    "Сессия роли мертва — вопрос остаётся в карточке без адресата"
                );
                return Ok(());
            }
            Liveness::Unknown => {
                ctx.out.questions_deferred += 1;
                return Ok(());
            }
            Liveness::Alive => {}
        }
        if self.order_deferred(ctx, number, record, &target, Leg::Ask) {
            return Ok(());
        }
        // Входы модели и пика — живые, не замороженные на момент вопроса:
        // под дефером (пик до 4 ч, CUP, занятая цель) владелец мог поднять
        // приоритет или сменить сложность (#2007, шаг 2 «Доставки»).
        let fields = self.board.issue_fields(number).await?;
        let complexity = fields.complexity();
        let priority = fields.priority();
        let live_complexity = naming::complexity_name(complexity).to_string();
        let live_priority = naming::priority_name(priority).to_string();
        if live_complexity != record.complexity || live_priority != record.priority {
            ctx.out.questions_inputs_stale += 1;
            tracing::info!(
                event = "question.inputs_stale",
                number,
                qid = %record.qid,
                complexity = %record.complexity,
                live_complexity = %live_complexity,
                priority = %record.priority,
                live_priority = %live_priority,
                "Входы вопроса изменились за время ожидания — доставка по живым"
            );
        }
        let model = self.models.for_stage(role.slot(), complexity);
        let policy = peak_policy_for_model(ctx.plan.policy, &model, self.models.peak_provider());
        let in_peak = policy.peak.holds(self.clock.utc_minute());
        if in_peak
            && (priority != Priority::High || !crate::spawn_models::peak_high_bypass(role.slot()))
        {
            ctx.out.questions_deferred += 1;
            return Ok(());
        }
        // Цель актуализации — пик-резолв (#3296): High-bypass доставляет
        // в окно, но на фолбэк-модели алиаса, когда она задана.
        let model = self
            .models
            .peak_model_for_stage(role.slot(), complexity, in_peak);
        if *ctx.active_now >= ctx.plan.policy.cup {
            ctx.out.questions_deferred += 1;
            tracing::info!(
                event = "question.held_cup",
                number,
                qid = %record.qid,
                active = *ctx.active_now,
                cap = ctx.plan.policy.cup,
                "Вопрос отложен: CUP cap"
            );
            return Ok(());
        }
        self.actualize_session_model(bp, number, &target, &model, fields.direct())
            .await?;
        if !self.session_idle(bp, &target).await {
            ctx.out.questions_deferred += 1;
            return Ok(());
        }
        let text = self.comment_text(number, &record.comment_id).await?;
        let prompt = question_prompt(&bp.project, number, record, &question_body(&text), &target);
        gateway.switch_agent(&target, role.agent()).await?;
        gateway.prompt(&target, &prompt).await?;
        let was_holder = ctx
            .holders
            .get(&target)
            .is_some_and(|holder| holder.holds(role.slot()));
        let now = self.clock.now_ms();
        // Условный переход: пока шёл промпт, роль могла ответить
        // (`Queued → Answered`) — ответ не перетирается доставкой.
        let qid = record.qid.clone();
        let live = (live_complexity, live_priority);
        let _ = self.state.mutate_question(
            &bp.board,
            number,
            &qid,
            Box::new(move |fresh| {
                apply_delivery(fresh, now, was_holder, &live.0, &live.1);
                Ok(())
            }),
        );
        *ctx.active_now += 1;
        ctx.out.questions_delivered += 1;
        tracing::info!(
            event = "question.delivered",
            number,
            qid = %record.qid,
            role = role.wire(),
            session = %target,
            target_was_holder = was_holder,
            "Вопрос доставлен в сессию роли"
        );
        Ok(())
    }

    /// Обратная нога: ответ или исход — спрашивающему, его шлюзом.
    /// Пик применяется по модели слота спрашивающего (#2206): доставка
    /// ответа тоже запускает ход, и обход окна здесь недопустим.
    async fn answer_leg(
        &self,
        ctx: &mut Pass<'_>,
        bp: &BoardPlan,
        number: u64,
        record: &mut QuestionRecord,
    ) -> UsecaseResult<()> {
        if record.answer_notified || record.answer_undelivered {
            return Ok(());
        }
        if record.is_open() {
            return Ok(());
        }
        let asker = record.asker_session.clone();
        let Some(gateway) = self.sessions.executor(&record.asker_executor) else {
            self.mark_undelivered(bp, number, record, "executor is gone");
            return Ok(());
        };
        match gateway.liveness(&asker).await {
            Liveness::Dead => {
                self.mark_undelivered(bp, number, record, "asker session is dead");
                return Ok(());
            }
            Liveness::Unknown => {
                ctx.out.answers_deferred += 1;
                return Ok(());
            }
            Liveness::Alive => {}
        }
        // #2206: обратная нога — тоже запуск хода. Слот спрашивающего
        // берётся из статуса на момент вопроса, модель и приоритет — живые
        // (как на ноге вопроса); high-обход снят для ревьюер-стадий.
        let asker_slot = naming::parse_status(&record.round_status)
            .stage_slot()
            .unwrap_or(Slot::Dev);
        let fields = self.board.issue_fields(number).await?;
        let model = self.models.for_stage(asker_slot, fields.complexity());
        let policy = peak_policy_for_model(ctx.plan.policy, &model, self.models.peak_provider());
        if policy.peak.holds(self.clock.utc_minute())
            && (fields.priority() != Priority::High
                || !crate::spawn_models::peak_high_bypass(asker_slot))
        {
            ctx.out.answers_deferred += 1;
            tracing::info!(
                event = "question.answer_deferred_peak",
                number,
                qid = %record.qid,
                slot = naming::slot_key(asker_slot),
                "Ответ спрашивающему отложен: пик-окно целевого провайдера"
            );
            return Ok(());
        }
        if self.order_deferred(ctx, number, record, &asker, Leg::Answer) {
            return Ok(());
        }
        if *ctx.active_now >= ctx.plan.policy.cup {
            ctx.out.answers_deferred += 1;
            return Ok(());
        }
        if !idle_on(gateway.as_ref(), &asker).await {
            ctx.out.answers_deferred += 1;
            return Ok(());
        }
        let prompt = if record.is_closed() {
            let text = self.comment_text(number, answer_comment_id(record)).await?;
            answer_prompt(&bp.project, number, record, &text)
        } else {
            let reason = match &record.state {
                QuestionStateWire::Unanswered { reason, .. } => UnansweredReason::from(reason),
                _ => UnansweredReason::NoSession,
            };
            unanswered_prompt(&bp.project, number, record, reason.wire())
        };
        let delivered_state = record.state.clone();
        gateway.prompt(&asker, &prompt).await?;
        // Условная отметка: пока шёл промпт, роль могла ответить позже
        // исхода (`Unanswered → Answered`) — тогда отметка не ставится,
        // и следующий тик донесёт настоящий ответ (#2007, Low-4).
        let qid = record.qid.clone();
        let updated = self.state.mutate_question(
            &bp.board,
            number,
            &qid,
            Box::new(move |fresh| {
                mark_answer_delivered(fresh, &delivered_state);
                Ok(())
            }),
        );
        if let Ok(Some(fresh)) = updated {
            *record = fresh;
        }
        *ctx.active_now += 1;
        ctx.out.answers_delivered += 1;
        tracing::info!(
            event = "question.answer_delivered",
            number,
            qid = %record.qid,
            session = %asker,
            closed = record.is_closed(),
            "Ответ/исход вопроса доставлен спрашивающему"
        );
        self.note_status_drift(bp, number, record, ctx.out).await;
        Ok(())
    }

    /// Эвристика дрейфа статуса: смена статуса строки при закрытом вопросе,
    /// где цель не была держателем. Сигнал для чтения лога, не вердикт
    /// (легитимный перевод держателем тоже считается).
    async fn note_status_drift(
        &self,
        bp: &BoardPlan,
        number: u64,
        record: &QuestionRecord,
        out: &mut TickOutcome,
    ) {
        if !record.is_closed() || record.target_was_holder() {
            return;
        }
        let Ok(Some(current)) = self.board.row_status(&bp.board, number).await else {
            return;
        };
        let to = naming::status_name(current);
        if to == record.round_status {
            return;
        }
        out.questions_status_moved += 1;
        tracing::warn!(
            event = "question.status_moved_while_open",
            number,
            qid = %record.qid,
            from = %record.round_status,
            to,
            "Статус строки сдвинулся, пока вопрос был открыт — проверь, кто двигал"
        );
    }

    /// TTL: вопрос, не закрытый за горизонт, получает исход. Пик-окно и
    /// CUP-дефер не продлевают ожидание бесконечно.
    fn expire_if_due(
        &self,
        board: &str,
        number: u64,
        record: &mut QuestionRecord,
        out: &mut TickOutcome,
    ) {
        let now = self.clock.now_ms();
        let ttl = crate::runtime_values::questions_ttl_ms();
        if !record.is_open() || now.saturating_sub(record.asked_ms) <= ttl {
            return;
        }
        let reason = match &record.state {
            QuestionStateWire::Delivered { target, .. } => UnansweredReason::Silent {
                target: target.clone(),
            },
            _ => match record.target() {
                Some(target) => UnansweredReason::Undelivered {
                    target: target.to_string(),
                },
                None => UnansweredReason::NoSession,
            },
        };
        // Условный переход: ответ роли, пришедший в окне прохода, остаётся
        // ответом, а не «нет ответа к TTL» (#2007, Low-1).
        let qid = record.qid.clone();
        let log_reason = reason.clone();
        let updated = self.state.mutate_question(
            board,
            number,
            &qid,
            Box::new(move |fresh| {
                if !fresh.is_open() {
                    return Ok(());
                }
                let next = fresh.state().unanswered(reason.clone(), now)?;
                fresh.set_state(next);
                Ok(())
            }),
        );
        let Ok(Some(fresh)) = updated else {
            return;
        };
        let expired = matches!(
            fresh.state,
            QuestionStateWire::Unanswered { at, .. } if at == now
        );
        *record = fresh;
        if !expired {
            return;
        }
        out.questions_unanswered += 1;
        tracing::info!(
            event = "question.unanswered",
            board,
            number,
            qid = %record.qid,
            reason = log_reason.wire(),
            "Вопрос агента истёк по TTL"
        );
    }

    /// Правило порядка: сессия, ждущая стадийную доставку входа, вопрос или
    /// ответ не получает. true — дефер (счётчик и лог уже сделаны).
    fn order_deferred(
        &self,
        ctx: &mut Pass<'_>,
        number: u64,
        record: &QuestionRecord,
        session: &str,
        leg: Leg,
    ) -> bool {
        if !ctx
            .holders
            .get(session)
            .is_some_and(|holder| holder.blocked)
        {
            return false;
        }
        match leg {
            Leg::Ask => {
                ctx.out.questions_order_deferred += 1;
                tracing::debug!(
                    event = "question.order_deferred",
                    number,
                    qid = %record.qid,
                    target = %session,
                    "Вопрос деферится: сессия-цель ждёт стадийную доставку входа"
                );
            }
            Leg::Answer => {
                ctx.out.answers_order_deferred += 1;
                tracing::debug!(
                    event = "question.answer_order_deferred",
                    number,
                    qid = %record.qid,
                    session = %session,
                    "Ответ деферится: строка спрашивающего ждёт стадийную доставку"
                );
            }
        }
        true
    }

    fn mark_undelivered(
        &self,
        bp: &BoardPlan,
        number: u64,
        record: &mut QuestionRecord,
        reason: &str,
    ) {
        let _ = self.state.mutate_question(
            &bp.board,
            number,
            &record.qid,
            Box::new(|fresh| {
                fresh.answer_undelivered = true;
                Ok(())
            }),
        );
        tracing::warn!(
            event = "question.answer_undelivered",
            number,
            qid = %record.qid,
            session = %record.asker_session,
            reason,
            "Обратная нога вопроса недоставляема — терминально, ретраев нет"
        );
    }

    /// Текст коммента-носителя по id (канонический носитель вопроса/ответа).
    async fn comment_text(&self, number: u64, id: &str) -> UsecaseResult<String> {
        let comments = self.board.latest_comments(number).await?;
        comments
            .into_iter()
            .find(|c| c.id == id)
            .map(|c| c.body)
            .ok_or_else(|| {
                UsecaseError::Board(format!(
                    "comment {id} of #{number} is not in the carrier feed — delivery retries"
                ))
            })
    }
}

/// idle-проба через конкретный шлюз (спрашивающий — не проекта адресата).
pub(crate) async fn idle_on(gateway: &dyn AgentSessionGateway, session: &str) -> bool {
    matches!(
        gateway.last_assistant_reply(session).await,
        Ok(Some(reply)) if reply.is_latest && reply.finished
    )
}

/// Переход доставки вопроса: слот, живые входы и `Queued → Delivered`.
/// Ответ, пришедший, пока шёл промпт, остаётся `Answered` — доставка не
/// перетирает запись (#2007, Common-2).
pub(crate) fn apply_delivery(
    fresh: &mut QuestionRecord,
    now: u64,
    was_holder: bool,
    complexity: &str,
    priority: &str,
) {
    fresh.target_was_holder = was_holder;
    fresh.complexity = complexity.to_string();
    fresh.priority = priority.to_string();
    if matches!(fresh.state, QuestionStateWire::Queued { .. }) {
        if let Ok(next) = fresh.state().deliver(now) {
            fresh.set_state(next);
        }
    }
}

/// Отметка обратной ноги: ставится, только если состояние не уехало с
/// момента доставки промпта (поздний ответ роли → следующий тик донесёт
/// настоящий ответ, #2007, Low-4).
pub(crate) fn mark_answer_delivered(fresh: &mut QuestionRecord, delivered: &QuestionStateWire) {
    if fresh.state == *delivered {
        fresh.answer_notified = true;
    }
}

fn answer_comment_id(record: &QuestionRecord) -> &str {
    match &record.state {
        QuestionStateWire::Answered { comment_id, .. } => comment_id,
        _ => "",
    }
}
