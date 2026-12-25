//! Аналитика (замена триажа, #1135): все строки Analys досок образуют
//! одну волну → одна мастер-сессия аналитика на проект (методичка
//! agents/analyst: sourcing, соразмерность рамок, вердикты через MCP).

use crate::compact::CompactPolicy;
use crate::error::UsecaseResult;
use crate::pipeline::compact_pass::CompactPass;
use crate::ports::{SessionInfo, SessionSpec, TaskBoardRepo, TickStateStore};
use crate::spawn_models::SpawnModels;
use std::sync::Arc;
use uwuwu_domain::{Agent, AgentSlot, PeakWindow, SpawnModel, Status, Task};

// Кулдаун волны — [pipeline] analyst_wave_cooldown_ms (uwuwu#1798).
// Цикл-гвард Analys↔Review Analys снесён вместе с этапом ревью (#2969):
// кругов больше нет — аналитик завершает строку в Todo напрямую.

pub struct AnalystUseCase {
    pub board: Arc<dyn TaskBoardRepo>,
    /// Доски аналитики: (проект, доска, чекаут) — волна собирает со всех.
    pub boards: Vec<AnalystBoard>,
    /// Роутер «проект → executor»: спавн волны — гейтвей проекта доски.
    pub sessions: Arc<crate::router::SessionRouter>,
    pub state: Arc<dyn TickStateStore>,
    pub clock: Arc<dyn crate::ports::Clock>,
    pub models: Arc<SpawnModels>,
    /// Пик-окно GLM: компакт-проход откладывается целиком (политика
    /// запуска будильника, UC-05). Волны пик-гейта не несут (канон #1135).
    pub peak: PeakWindow,
    /// Автокомпакт мастер-сессии аналитика (#1607, срез 4; приказ
    /// владельца 22.12.2026 #2968 — каждый тик без idle/коулдаун/CUP-гейтов,
    /// живой конфиг idle_min=0/cooldown_min=0). None — проход off.
    pub compact: Option<CompactPolicy>,
}

/// Доска аналитики: где искать очередь и где спавнить агента.
#[derive(Debug, Clone)]
pub struct AnalystBoard {
    pub project: String,
    pub board: String,
    pub checkout: String,
}

/// Дословный маркер волны в промпте — контракт мок-стенда
/// (mock_opencode::stage_action_of_prompt); правка промпта через него.
pub const ANALYST_WAVE_MARKER: &str = "Analytics wave (project {project})";

/// Роль мастер-привязки аналитика (#1607): та же форма «роль:проект»,
/// что у ревьювера (#1634) — одна коллекция, один компакт-примитив.
fn analyst_role() -> &'static str {
    crate::naming::agent_name(Agent::Analyst)
}

/// Канонический raw модели спавна: provider/id[#variant] — контракт
/// сравнения C1 (модель рождения против карты), как у ревьювера.
fn model_raw(sm: &SpawnModel) -> String {
    match &sm.variant {
        Some(v) => format!("{}/{}#{v}", sm.model.provider(), sm.model.id()),
        None => format!("{}/{}", sm.model.provider(), sm.model.id()),
    }
}

impl AnalystUseCase {
    /// Один проход: по каждой доске — не больше одного спавна за тик,
    /// очередь доски летит в одну сессию пачкой (мультиборд: чекаут и
    /// проект — своей доски, C3 ревью).
    pub async fn tick(&self) -> UsecaseResult<usize> {
        // ≤1 живого аналитика: busy-признак («ход в полёте», #1231) —
        // outcome атрибут последнего финала и при новом ходе не
        // очищается, дубль-волна на 2+ ходе аналитика была незаметна.
        // Деградация по исполнителю (#1450): волна считается по живому
        // union — отказ одного исполнителя не останавливает волну
        let (scan, failed) = self.sessions.list_sessions_reachable().await;
        if !failed.is_empty() {
            tracing::warn!(
                event = "analys.list_degraded",
                executors = ?failed,
                "Аналитика: часть исполнителей недоступна — волна по живому union"
            );
        }
        // Гигиена привязок (#1607, как у ревьювера #1634): проекты, ушедшие
        // из конфига, не держат сирот в state.json. Вне компакт-прохода:
        // работает и при выключенной секции [compact].
        let live_projects: std::collections::HashSet<String> =
            self.boards.iter().map(|b| b.project.clone()).collect();
        if self.state.prune_master_role(analyst_role(), &live_projects) {
            if let Err(e) = self.state.save() {
                tracing::warn!(event = "analys.prune_save_failed", error = %e, "Гигиена привязок не персистится");
            }
        }
        // Компакт-проход мастер-сессий (срез 4) — до волн.
        if let Some(policy) = &self.compact {
            self.compact_pass(policy, &scan).await;
        }
        // Глобальный alive-гвард снят (#2413, слово владельца): проекты
        // не блокируют друг друга — волна идёт по каждой доске независимо
        // от занятости аналитика другого проекта; внутри проекта ход
        // сериализует мастер-привязка (reuse живой сессии) и кулдауны
        // строк ниже. Это не CUP — волна по-прежнему поверх
        // капа (#2112), сессии роли в busy-подсчёте тика остаются.
        let now = self.clock.now_ms();
        let mut spawned = 0usize;
        for tb in &self.boards {
            let rows = match self.board.read_board(&tb.board).await {
                Ok(rows) => rows,
                Err(e) => {
                    tracing::warn!(event = "analys.board_failed",
                        board = %tb.board, error = %e, "Аналитика: доска не прочитана");
                    continue;
                }
            };
            let mut wave: Vec<&Task> = Vec::new();
            for t in &rows {
                if t.status() != Status::Analys || t.title().is_empty() {
                    continue;
                }
                // ⏰-тайтлы — крон-семейство (остаток миграции ADR-103):
                // ран-карточки и мастера-строки мимо аналитики
                if t.title().starts_with('⏰') {
                    continue;
                }
                let fresh = self
                    .state
                    .last_analys_ms(&tb.board, t.number())
                    .map(|ts| {
                        now.saturating_sub(ts) >= crate::runtime_values::analyst_wave_cooldown_ms()
                    })
                    .unwrap_or(true);
                if !fresh {
                    continue;
                }
                wave.push(t);
            }
            if wave.is_empty() {
                continue;
            }
            // порядок пачки — приоритет очереди (high → … → пусто)
            wave.sort_by_key(|t| t.priority().rank());
            // Спавн ДО зарядки кулдауна (канон «failed spawn не заряжает»):
            // сбой гейтвея не заряжает кулдаун волны.
            // Пик-фолбэк алиаса (#2738): в пик-окне волна создаётся на
            // фолбэк-модели; привязка по модели пересоздаст сессию сама.
            let sm = self
                .models
                .peak_model_for_agent(Agent::Analyst, self.peak.holds(self.clock.utc_minute()));
            let expected = model_raw(&sm);
            let sm_card = sm.clone();
            let spec = SessionSpec {
                directory: tb.checkout.clone(),
                title: format!("{} аналитика волны", Agent::Analyst.emoji()),
                agent: AgentSlot::Role(Agent::Analyst),
                custom_agent: None,
                model: sm.model,
                variant: sm.variant,
                bootstrap: false,
            };
            let role = analyst_role();
            let gateway = self.sessions.project(&tb.project);
            let prompt = analyst_prompt(&tb.project, &wave);
            enum WaveAct {
                Reuse(String),
                Switch(String),
                Recreate,
                Defer,
            }
            // Мастер-сессия проекта (#1607, срез 2б; форма — #1634):
            // привязка жива — волна едет в неё же. Расхождение только по
            // модели (#3125): живая сессия свитчится на модель карты и
            // контекст сохраняется — пересоздание ради смены карты теряло
            // мастер-сессию на каждой правке spawn_settings. Мёртвая или
            // разошедшаяся по checkout — пересоздание.
            let act = match self.state.master_binding(role, &tb.project) {
                Some((session, bound_model, bound_checkout)) if bound_checkout == tb.checkout => {
                    match gateway.liveness(&session).await {
                        crate::ports::Liveness::Alive if bound_model == expected => {
                            WaveAct::Reuse(session)
                        }
                        crate::ports::Liveness::Alive => WaveAct::Switch(session),
                        crate::ports::Liveness::Dead => WaveAct::Recreate,
                        crate::ports::Liveness::Unknown => WaveAct::Defer,
                    }
                }
                Some((session, _, _)) => {
                    tracing::info!(
                        event = "analys.diverged",
                        project = %tb.project,
                        session = %session,
                        "Привязка разошлась по checkout — пересоздание"
                    );
                    WaveAct::Recreate
                }
                None => WaveAct::Recreate,
            };
            // Switch-шаг (#3125): модель на живой сессии + обновлённая
            // привязка ДО промпта; сбой свитча волну не доставляет.
            let switched = matches!(act, WaveAct::Switch(_));
            if let WaveAct::Switch(session) = &act {
                if let Err(e) = gateway.switch_model(session, sm_card.clone()).await {
                    tracing::warn!(
                        event = "analys.model_switch_failed",
                        board = %tb.board,
                        session = %session,
                        error = %e,
                        "Свитч модели мастер-сессии не доставлен — волна следующим тиком"
                    );
                    continue;
                }
                self.state
                    .set_master_binding(role, &tb.project, session, &expected, &tb.checkout);
                if let Err(e) = self.state.save() {
                    tracing::warn!(
                        event = "analys.state_save_failed",
                        board = %tb.board,
                        error = %e,
                        "Привязка не персистится — рестарт может дать дубль"
                    );
                }
                tracing::info!(
                    event = "analys.model_switched",
                    board = %tb.board,
                    session = %session,
                    model = %expected,
                    "Мастер-сессия переведена на модель карты без пересоздания (#3125)"
                );
            }
            match act {
                WaveAct::Defer => {
                    tracing::info!(
                        event = "analys.deferred_unknown",
                        project = %tb.project,
                        "Волна отложена: состояние привязки неизвестно"
                    );
                    continue;
                }
                WaveAct::Reuse(session) | WaveAct::Switch(session) => {
                    // Лимитная мастер-сессия (#3025): терминальный usage-отказ
                    // без superseded моложе TTL — волну не пингуем в известном
                    // лимите (ночной журнал аналитика: 9 одинаковых 1308 с
                    // каденсом тика). Кулдаун не заряжаем: следующий тик
                    // пересмотрит возраст отказа.
                    // После свитча модели (#3125) прошлый отказ был на другой
                    // модели — лимит-проба не держит волну.
                    let limited = !switched
                        && matches!(
                            gateway.last_turn_probe(&session).await,
                            Ok(Some(probe))
                                if probe.error.as_ref().is_some_and(|e| e.is_usage_limited())
                                    && !probe.superseded
                                    && now.saturating_sub(
                                        probe.death_created_ms.unwrap_or_default()
                                    ) < super::rate_limit_recovery::RATE_LIMIT_FALLBACK_TTL_MS
                        );
                    if limited {
                        tracing::info!(
                            event = "analys.rate_limit_held",
                            board = %tb.board,
                            session = %session,
                            rows = wave.len(),
                            "Мастер-сессия в usage-лимите: волна пропущена без пинга (#3025)"
                        );
                        continue;
                    }
                    if let Err(e) = gateway.prompt(&session, &prompt).await {
                        tracing::warn!(
                            event = "analys.prompt_failed",
                            board = %tb.board,
                            session = %session,
                            error = %e,
                            "Промпт в живую сессию не доставлен — ретрай следующим тиком"
                        );
                        continue;
                    }
                    for t in &wave {
                        self.state.mark_analys_spawn(&tb.board, t.number(), now);
                    }
                    tracing::info!(event = "analys.reused", board = %tb.board, rows = wave.len(),
                        session = %session, "Analyst wave reused master session");
                    continue;
                }
                WaveAct::Recreate => {
                    let fb = self.models.fallback_for_agent(Agent::Analyst);
                    let session = crate::spawn_models::create_session_with_fallback(
                        &gateway,
                        &spec,
                        fb.as_ref(),
                    )
                    .await?;
                    // Привязка — до промпта: сбой промпта не теряет волну,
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
                            event = "analys.state_save_failed",
                            board = %tb.board,
                            error = %e,
                            "Привязка не персистится — рестарт может дать дубль"
                        );
                    }
                    if let Err(e) = gateway.prompt(&session, &prompt).await {
                        tracing::warn!(
                            event = "analys.prompt_failed",
                            board = %tb.board,
                            session = %session,
                            error = %e,
                            "Промпт в новую сессию не доставлен — ретрай следующим тиком"
                        );
                        continue;
                    }
                    for t in &wave {
                        self.state.mark_analys_spawn(&tb.board, t.number(), now);
                    }
                    tracing::info!(event = "analys.spawned", board = %tb.board, rows = wave.len(),
                        session = %session, "Analyst wave spawned");
                    spawned += 1;
                }
            }
        }
        Ok(spawned)
    }

    /// Компакт-проход аналитика (#1607, срез 4): общая механика — в
    /// `pipeline::compact_pass`; роль задаёт префикс событий и пик-гейт
    /// целевого провайдера (#1680). Гоняется каждый тик аналитика до волн
    /// (приказ владельца 22.12.2026 #2968: автокомпакт каждый тик).
    async fn compact_pass(&self, policy: &CompactPolicy, scan: &[SessionInfo]) {
        CompactPass {
            role: analyst_role(),
            event_prefix: "analys",
            projects: &self.boards,
            sessions: &self.sessions,
            state: self.state.as_ref(),
            clock: self.clock.as_ref(),
            scan,
            policy,
            peak: Some(&self.peak),
            peak_provider: self.models.peak_provider(),
        }
        .run()
        .await;
    }
}

pub(crate) fn analyst_prompt(project: &str, rows: &[&Task]) -> String {
    let marker = ANALYST_WAVE_MARKER.replace("{project}", project);
    let mut list = String::new();
    for t in rows {
        list.push_str(&format!("- #{} «{}»\n", t.number(), t.title()));
    }
    format!(
        "{marker} — rows in Analys, the whole batch:\n\n{list}\n\
         Methodology: agents/analyst.md (loaded by opencode as your agent definition).\n\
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
