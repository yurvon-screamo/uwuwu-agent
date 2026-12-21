//! Ревьювер аналитики (#1135, мастер-сессия #1634): строки Review Analys
//! едут волной в живую мастер-сессию проекта (привязка роль x проект),
//! мертвая пересоздается, между волнами - нативный автокомпакт.
//! Отмена эфимерности #1588 старшим словом владельца 25.11.2026.

use crate::compact::CompactPolicy;
use crate::error::UsecaseResult;
use crate::pipeline::compact_pass::CompactPass;
use crate::ports::{SessionInfo, SessionSpec, TaskBoardRepo, TickStateStore};
use crate::spawn_models::SpawnModels;
use std::sync::Arc;
use uwuwu_domain::{Agent, AgentSlot, LoopOutcome, SpawnLoop, SpawnModel, Status, Task};

use crate::pipeline::analyst::AnalystBoard;

// Кулдаун ревью-волны — [pipeline] analyst_review_cooldown_ms (uwuwu#1798).

/// Роль мастер-привязки ревьювера (ключ привязки - роль:проект).
fn reviewer_role() -> &'static str {
    crate::naming::agent_name(Agent::AnalystReviewer)
}

/// Канонический raw модели спавна: provider/id[#variant] - контракт
/// сравнения C1 (модель рождения против карты).
fn model_raw(sm: &SpawnModel) -> String {
    match &sm.variant {
        Some(v) => format!("{}/{}#{v}", sm.model.provider(), sm.model.id()),
        None => format!("{}/{}", sm.model.provider(), sm.model.id()),
    }
}

pub struct AnalystReviewUseCase {
    pub board: Arc<dyn TaskBoardRepo>,
    /// Доски: те же, что у аналитика (волна собирает со всех).
    pub boards: Vec<AnalystBoard>,
    /// Роутер проект -> executor: волна ревьювера - гейтвей проекта.
    pub sessions: Arc<crate::router::SessionRouter>,
    pub state: Arc<dyn TickStateStore>,
    pub clock: Arc<dyn crate::ports::Clock>,
    pub models: Arc<SpawnModels>,
    /// Кап активных ходов исполнителя (policy.cup): гейт компакт-прохода.
    /// Сама ревью-волна идёт поверх капа, не ждёт слота (слово владельца
    /// 07.12.2026, #2112; та же семантика, что у ходов ботов в UC-05).
    pub cup: usize,
    /// Автокомпакт мастер-сессий между волнами (секция [compact];
    /// None - механика off).
    pub compact: Option<CompactPolicy>,
}

/// Дословный маркер волны ревью аналитики - контракт мок-стенда
/// (mock_opencode::stage_action_of_prompt); правка промпта через него.
pub const ANALYST_REVIEW_WAVE_MARKER: &str = "Analytics review (project {project})";

impl AnalystReviewUseCase {
    /// Один проход: по каждой доске - не больше одной волны за тик.
    /// Цикл-гвард ревью-контура (R2-C2): спавны ревьювера при неизменном
    /// статусе строки считаются SpawnLoop'ом - систематически умирающий
    /// ревьювер не ретраится вечно, строка уходит в Needs attention.
    pub async fn tick(&self) -> UsecaseResult<usize> {
        // Деградация по исполнителю (#1450): волна по живому union.
        let (scan, failed) = self.sessions.list_sessions_reachable().await;
        if !failed.is_empty() {
            tracing::warn!(
                event = "analys_review.list_degraded",
                executors = ?failed,
                "Ревью аналитики: часть исполнителей недоступна - волна по живому union"
            );
        }
        // Гигиена привязок (Low-1 ревью): проекты, ушедшие из конфига,
        // не держат сирот в state.json. Вне компакт-прохода: работает
        // и при выключенной секции [compact].
        let live_projects: std::collections::HashSet<String> =
            self.boards.iter().map(|b| b.project.clone()).collect();
        if self
            .state
            .prune_master_role(reviewer_role(), &live_projects)
        {
            if let Err(e) = self.state.save() {
                tracing::warn!(event = "analys_review.prune_save_failed", error = %e, "Гигиена привязок не персистится");
            }
        }
        // Компакт-проход мастер-сессий — до волн.
        if let Some(policy) = self.compact {
            self.compact_pass(&policy, &scan).await;
        }
        // Глобальный alive-гвард снят вместе с аналитиком (#2413):
        // ревью-волна одного проекта не ждёт занятости ревьювера другого.
        let now = self.clock.now_ms();
        let mut delivered = 0usize;
        for tb in &self.boards {
            let rows = match self.board.read_board(&tb.board).await {
                Ok(rows) => rows,
                Err(e) => {
                    tracing::warn!(event = "analys_review.board_failed",
                        board = %tb.board, error = %e, "Ревью аналитики: доска не прочитана");
                    continue;
                }
            };
            let mut candidates: Vec<&Task> = Vec::new();
            for t in &rows {
                if t.status() != Status::ReviewAnalys || t.title().is_empty() {
                    continue;
                }
                let fresh = self
                    .state
                    .last_analys_review_ms(&tb.board, t.number())
                    .map(|ts| {
                        now.saturating_sub(ts)
                            >= crate::runtime_values::analyst_review_cooldown_ms()
                    })
                    .unwrap_or(true);
                if !fresh {
                    continue;
                }
                candidates.push(t);
            }
            // Сортировка ДО построения гвардов: пары собираются в одном
            // порядке - zip не разъезжается (H1 ревью).
            candidates.sort_by_key(|t| t.priority().rank());
            let mut wave: Vec<&Task> = Vec::new();
            let mut guards: Vec<SpawnLoop> = Vec::new();
            for t in candidates {
                let mut guard = self
                    .state
                    .analys_review_loop(&tb.board, t.number())
                    .map(|(status, repeats)| {
                        let mut g = SpawnLoop::new(status);
                        for _ in 0..repeats {
                            g.register_spawn(status);
                        }
                        g
                    })
                    .unwrap_or_else(|| SpawnLoop::new(t.status()));
                if guard.register_spawn(t.status()) == LoopOutcome::Escalate {
                    self.escalate(tb, t, guard.repeats()).await;
                    continue;
                }
                wave.push(t);
                guards.push(guard);
            }
            if wave.is_empty() {
                continue;
            }
            // Матрица привязки (#1634 срез 2): живая - reuse, мертвая -
            // пересоздание, Unknown - отложенный ход без порчи привязки,
            // нет записи - спавн. Расхождение модели/чекаута (C1) -
            // пересоздание. Зарядка гвардов - только после успешной
            // доставки (канон failed spawn не заряжает).
            let sm = self.models.for_agent(Agent::AnalystReviewer);
            let expected = model_raw(&sm);
            let role = reviewer_role();
            let gateway = self.sessions.project(&tb.project);
            let prompt = analyst_review_prompt(&tb.project, &wave);
            enum WaveAct {
                Reuse(String),
                Recreate,
                Defer,
            }
            let act = match self.state.master_binding(role, &tb.project) {
                Some((session, bound_model, bound_checkout))
                    if bound_model == expected && bound_checkout == tb.checkout =>
                {
                    match gateway.liveness(&session).await {
                        crate::ports::Liveness::Alive => WaveAct::Reuse(session),
                        crate::ports::Liveness::Dead => WaveAct::Recreate,
                        crate::ports::Liveness::Unknown => WaveAct::Defer,
                    }
                }
                Some(_) => WaveAct::Recreate,
                None => WaveAct::Recreate,
            };
            match act {
                WaveAct::Defer => {
                    tracing::info!(
                        event = "analys_review.defer_unknown",
                        board = %tb.board,
                        "Волна отложена: состояние привязки неизвестно"
                    );
                    continue;
                }
                WaveAct::Reuse(session) => {
                    if let Err(e) = gateway.prompt(&session, &prompt).await {
                        tracing::warn!(
                            event = "analys_review.prompt_failed",
                            board = %tb.board,
                            session = %session,
                            error = %e,
                            "Промпт в живую сессию не доставлен - ретрай следующим тиком"
                        );
                        continue;
                    }
                    for (t, guard) in wave.iter().zip(guards.iter()) {
                        self.state.set_analys_review_loop(
                            &tb.board,
                            t.number(),
                            guard.status(),
                            guard.repeats(),
                        );
                        self.state
                            .mark_analys_review_spawn(&tb.board, t.number(), now);
                    }
                    tracing::info!(event = "analys_review.reused", board = %tb.board,
                        rows = wave.len(), session = %session, "Review wave reused master session");
                    delivered += 1;
                }
                WaveAct::Recreate => {
                    let spec = SessionSpec {
                        directory: tb.checkout.clone(),
                        title: format!("{} ревью аналитики", Agent::AnalystReviewer.emoji()),
                        agent: AgentSlot::Role(Agent::AnalystReviewer),
                        custom_agent: None,
                        model: sm.model,
                        variant: sm.variant,
                        bootstrap: false,
                    };
                    let fb = self.models.fallback_for_agent(Agent::AnalystReviewer);
                    let session = crate::spawn_models::create_session_with_fallback(
                        &gateway,
                        &spec,
                        fb.as_ref(),
                    )
                    .await?;
                    // Привязка - до промпта: сбой промпта не теряет волну,
                    // следующий тик reuse'ит свежую сессию и ретраит.
                    self.state.set_master_binding(
                        role,
                        &tb.project,
                        &session,
                        &expected,
                        &tb.checkout,
                    );
                    if let Err(e) = self.state.save() {
                        tracing::warn!(
                            event = "analys_review.state_save_failed",
                            board = %tb.board,
                            error = %e,
                            "Привязка не персистится - рестарт может дать дубль"
                        );
                    }
                    if let Err(e) = gateway.prompt(&session, &prompt).await {
                        tracing::warn!(
                            event = "analys_review.prompt_failed",
                            board = %tb.board,
                            session = %session,
                            error = %e,
                            "Промпт в новую сессию не доставлен - ретрай следующим тиком"
                        );
                        continue;
                    }
                    for (t, guard) in wave.iter().zip(guards.iter()) {
                        self.state.set_analys_review_loop(
                            &tb.board,
                            t.number(),
                            guard.status(),
                            guard.repeats(),
                        );
                        self.state
                            .mark_analys_review_spawn(&tb.board, t.number(), now);
                    }
                    tracing::info!(event = "analys_review.spawned", board = %tb.board,
                        rows = wave.len(), session = %session, "Analyst-review wave spawned");
                    delivered += 1;
                }
            }
        }
        Ok(delivered)
    }

    /// Компакт-проход ревьювера (#1634 срез 3): общая механика — в
    /// `pipeline::compact_pass`; роль задаёт префикс событий. Пик-гейта
    /// нет (в отличие от аналитика) — осознанное различие, не дрейф.
    async fn compact_pass(&self, policy: &CompactPolicy, scan: &[SessionInfo]) {
        CompactPass {
            role: reviewer_role(),
            event_prefix: "analys_review",
            projects: &self.boards,
            sessions: &self.sessions,
            state: self.state.as_ref(),
            clock: self.clock.as_ref(),
            scan,
            policy,
            cup: self.cup,
            peak: None,
            peak_provider: self.models.peak_provider(),
        }
        .run()
        .await;
    }

    /// Петля ревью-спавнов: строка -> Needs attention + коммент владельцу.
    /// Порядок: статус -> сброс счётчика (сбой статуса счётчик сохраняет).
    async fn escalate(&self, tb: &AnalystBoard, task: &Task, repeats: u32) {
        tracing::warn!(
            event = "analys_review.loop_escalated",
            number = task.number(),
            repeats,
            "Ревью-спавны без прогресса статуса"
        );
        if let Err(e) = self
            .board
            .set_status(&tb.board, task.number(), Status::NeedsAttention)
            .await
        {
            tracing::error!(event = "analys_review.escalate_failed", number = task.number(), error = %e, "Эскалация не применилась");
            return;
        }
        self.state
            .clear_analys_review_loop(&tb.board, task.number());
        if let Err(e) = self
            .board
            .post_comment(
                task.number(),
                &format!(
                    "⚠︎ Analytics review loop guard: {repeats} reviewer spawns without status \
                     progress (the row waits in Review Analys). The row moved to \
                     Needs attention - owner's triage."
                ),
            )
            .await
        {
            tracing::error!(event = "analys_review.escalate_comment_failed", number = task.number(), error = %e, "Коммент эскалации не ушёл");
        }
    }
}

pub(crate) fn analyst_review_prompt(project: &str, rows: &[&Task]) -> String {
    let marker = ANALYST_REVIEW_WAVE_MARKER.replace("{project}", project);
    let mut list = String::new();
    for t in rows {
        list.push_str(&format!("- #{} «{}»\n", t.number(), t.title()));
    }
    format!(
        "{marker} — rows in Review Analys, the whole wave:\n\n{list}\n\
         Methodology: agents/analyst-reviewer.md (loaded by opencode as your agent definition).\n\
         Comment channels (#2399): every pair comment MUST pass channel: \"analys\" explicitly\n\
         (the analyst wave has no slot cell, so the session default cannot resolve the pair);\n\
         owner communication — channel \"user\". Read context with task_get comments_channel:\n\
         \"analys\" for the pair thread and \"user\" for the owner thread.\n\
         Pass session (echo $OPENCODE_SESSION_ID) in every task_comment — the server\n\
         stamps the wave role as the comment author (#2605).\n\
         Act per that methodology for every row.\n\
         After an owner reply in chat, fix the reply in the body and pass\n\
         owner_answer with the source status when clearing Needs attention, with your \
         session (echo $OPENCODE_SESSION_ID) in the same task_edit call — a factory call \
         with owner_answer but no valid session is refused before the mutation (#2789); \
         the server itself posts the reply verbatim as the owner's comment in the \
         user channel; do not post your own copy of the owner's reply. If the \
         receipt reports NOT relayed, post the owner word yourself; a word not \
         passed as owner_answer you record as a comment in the user channel \
         as before."
    )
}
