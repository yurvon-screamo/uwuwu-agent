//! Дример: пост-обработка завершённой работы (REST-only, без opencode.db —
//! решение #1133). Два юнита, два триггера (заказ владельца 10.12.2026):
//! задача в Done — один задачный ран на строку (пакет её сессий + тело как
//! рамка, #1956); сессия вне задачи (крон) после остановки — посессионный
//! ран. Инвариант носителя: 1 юнит = 1 дример-сессия (ADR-005); маркер
//! обработки — watermark (revival ниже делает юнит кандидатом снова,
//! #1306), вечный скип — только не-источники опыта (боты).
use crate::error::UsecaseResult;
use crate::naming;
use crate::ports::{
    Clock, DreamerMark, SessionInfo, SessionSpec, TaskBoardRepo, TaskDream, TaskDreamerStore,
    TickStateStore,
};
use crate::router::SessionRouter;
use crate::spawn_models::SpawnModels;
use std::collections::HashSet;
use std::sync::Arc;
use uwuwu_domain::{Agent, AgentSlot, PeakWindow, Slot, Status, Task};

/// Страховка от вечного маркера `tool-calls` после оборванного хода:
/// глубокий прогон может длиться часами, но маркер старше горизонта
/// уже не удерживает пост-обработку (прецедент зомби-гарда session_busy).
const TURN_STALE_MS: u64 = 6 * 60 * 60_000;

/// Горизонт хранения метки задачного рана для строк, ушедших с досок:
/// архивация холодного ящика строку не возвращает, окно страхует реопен.
pub const TASK_DREAM_RETENTION_MS: u64 = 30 * 24 * 60 * 60_000;

/// Агенты, чьи сессии не являются «рабочими» для дримера.
const SKIP_AGENTS: [Agent; 2] = [Agent::Dreamer, Agent::Analyst];

/// Доска задачного рана: строки читаются с доски, носитель рана живёт в
/// мастер-чекауте проекта, сессии строки опознаются по env-корню.
/// Форма повторяет AnalystBoard, плюс env_root (#1956).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DreamerBoard {
    pub project: String,
    pub board: String,
    pub checkout: String,
    pub env_root: String,
}

/// Зависимости задачного рана (#1956): доски, носитель строк и метки
/// Done-циклов. `None` в DreamerUseCase.tasks — юнит-тесты посессионного
/// пути: задачный контур не сконфигурирован, сессии никому не принадлежат.
pub struct TaskDreamerDeps {
    pub board: Arc<dyn TaskBoardRepo>,
    pub boards: Vec<DreamerBoard>,
    pub state: Arc<dyn TaskDreamerStore>,
}

pub struct DreamerUseCase {
    /// Роутер «проект → executor» (#1203): скан сессий — strict union
    /// (busy-учёт капа — решение по агрегату, #1203/#1231), собственный
    /// спавн — дефолтный исполнитель.
    pub sessions: Arc<SessionRouter>,
    pub state: Arc<dyn TickStateStore>,
    pub clock: Arc<dyn Clock>,
    pub models: Arc<SpawnModels>,
    pub checkout: String,
    /// Единый кап активных ходов исполнителя (policy.cup): дример-спавн
    /// откладывается при полном капе (#1231).
    pub cup: usize,
    /// Пик-окно провайдера (policy.peak): дрим-действия не запускаются,
    /// пока окно держится для модели дримера (задача #2113).
    pub peak: PeakWindow,
    /// Задачный ран (#1956): доски, носитель строк, метки Done-циклов.
    pub tasks: Option<TaskDreamerDeps>,
}

impl DreamerUseCase {
    /// Актуализация модели носителя дримера перед wakeup-промптом
    /// (#2741): пик-резолв в обе стороны — в пик-окне сессия уходит
    /// на фолбэк-модель алиаса, после окна возвращается на основную
    /// (switch идемпотентен в адаптере: та же модель — без POST).
    pub(super) async fn actualize_dreamer_model(
        &self,
        gateway: &crate::router::Gateway,
        session: &str,
    ) -> UsecaseResult<()> {
        let in_peak = self.peak.holds(self.clock.utc_minute());
        let target = self.models.peak_model_for_agent(Agent::Dreamer, in_peak);
        gateway.switch_model(session, target).await?;
        Ok(())
    }

    /// Носитель в usage-лимите (#3025): терминальный usage-отказ без
    /// superseded моложе TTL хвоста журнала. Пинговать такую сессию —
    /// сжечь ход тем же 1308 (прецедент 23.12: спавны и повторы дримеров
    /// в окне лимита GLM).
    pub(super) async fn carrier_usage_limited(
        &self,
        gateway: &crate::router::Gateway,
        session: &str,
    ) -> bool {
        matches!(
            gateway.last_turn_probe(session).await,
            Ok(Some(probe))
                if probe.error.as_ref().is_some_and(|e| e.is_usage_limited())
                    && !probe.superseded
                    && self.clock.now_ms().saturating_sub(
                        probe.death_created_ms.unwrap_or_default()
                    ) < super::rate_limit_recovery::RATE_LIMIT_FALLBACK_TTL_MS
        )
    }

    /// Свежайший дример скана в usage-лимите (#3025): спавн нового
    /// носителя на ту же модель в том же окне — тот же отказ без работы,
    /// поэтому весь проход откладывается до пробного окна. Провайдер-
    /// лимит общий для спавнов по разным целям; одна проба по свежей
    /// дример-сессии скана открывает/держит окно на всех.
    pub(super) async fn recent_dreamer_limited(
        &self,
        list: &[SessionInfo],
        gateway: &crate::router::Gateway,
    ) -> bool {
        let Some(latest) = list
            .iter()
            .filter(|s| naming::parse_agent(&s.agent) == Some(Agent::Dreamer))
            .max_by_key(|s| s.updated_ms)
        else {
            return false;
        };
        self.carrier_usage_limited(gateway, &latest.id).await
    }

    /// Один проход: до одного дрим-действия за тик (спавн нового носителя
    /// или wakeup существующего — ADR-005 1:1). Сначала задачный ран
    /// (Done-строка — целевой триггер владельца), затем посессионный для
    /// сессий вне задач. Агрегатный предел — общий CUP, пик-окно —
    /// единственный запрет на запуск пост-обработки. Число живых дримеров
    /// не ограничено.
    pub async fn tick(&self) -> UsecaseResult<usize> {
        let now = self.clock.now_ms();
        // Деградация по исполнителю (#1450): busy-учёт капа по живому union —
        // отказ одного исполнителя дримера не останавливает (пост-обработка
        // догоняет на следующем тике).
        let (list, failed) = self.sessions.list_sessions_reachable().await;
        if !failed.is_empty() {
            tracing::warn!(
                event = "dreamer.list_degraded",
                executors = ?failed,
                "Дример: часть исполнителей недоступна — по живому union, prune отложен"
            );
        }
        // Гигиена state сразу после живого скана и ДО гвардов (#1306):
        // записи умерших сессий не копятся, даже когда тик уходит
        // через пик-окно или CUP-гвард. Полное зрение — условие prune
        // (#1450, ревью): частичный список снёс бы записи сессий, живых
        // на офлайн-исполнителе; пауза на время деградации откладывает
        // гигиену и записей ЖИВОГО исполнителя — рост ограничен окном
        // отказа, догоняет при возврате полного зрения.
        let live: HashSet<String> = list.iter().map(|s| s.id.clone()).collect();
        if failed.is_empty() {
            self.state.prune_dreamer(&live, now);
        }
        // Peak-окно держит дрим-действия целевого провайдера (#2113): модель
        // дримера — та же, что у спавна носителя; чужие провайдеры работают
        // в окне. Гейт считается временем каждого тика: отложенного носителя
        // нет, кандидат остаётся и обрабатывается после конца окна. Гигиена
        // state выше уже сделана — пик не копит мёртвые записи.
        // Пик-фолбэк (#2738): в окне носитель создаётся на фолбэк-модели
        // алиаса; defer — только когда фолбэка вне пика нет.
        let in_peak = self.peak.holds(self.clock.utc_minute());
        let dreamer_model = self.models.peak_model_for_agent(Agent::Dreamer, in_peak);
        if crate::spawn_models::peak_applies(&dreamer_model, self.models.peak_provider()) && in_peak
        {
            tracing::info!(
                event = "dreamer.deferred_peak",
                model = %format!("{}/{}", dreamer_model.model.provider(), dreamer_model.model.id()),
                "Дрим-действия отложены: peak-окно провайдера"
            );
            return Ok(0);
        }
        // Живой дример (в том числе сессия крон-аудита) не занимает слот:
        // пост-обработка не ограничена числом дримеров. Дубль-спавн той же
        // сессии закрывает пер-сессионный гард `is_fresh_candidate` (s.busy)
        // и реестр линков ADR-005 1:1 в `dreamer_carrier`.
        // CUP-гвард (#1231): дример-спавн откладывается при полном капе.
        let busy = crate::router::busy_count(&list);
        if busy >= self.cup {
            tracing::info!(
                event = "dreamer.held_cup",
                active = busy,
                cap = self.cup,
                "Дример-спавн отложен: CUP cap"
            );
            return Ok(0);
        }
        // Seed посессионного пути: после пик-/CUP-гардов, до task_pass.
        self.sessions_seed(&list, failed.is_empty());
        // Задачный ран первым (#1956): Done-строка владельца — главный
        // триггер, посессионный путь ниже обслуживает только сессии вне
        // задач (кроны) и ждёт своей очереди.
        // Сверка финала посессионных ранов впереди задачного прохода
        // (#3129): иначе бэклог Done-строк голодает её на весь тик,
        // и оборванный лимитом ран не повторяется после сброса окна.
        if self.session_final_pass(&list, failed.is_empty()).await? {
            return Ok(1);
        }
        if self.task_pass(&list, &live, &failed).await? {
            return Ok(1);
        }
        // Последовательный обход вместо `find`: живой джоб и ход с тулой —
        // асинхронные пробы, поэтому «первый подходящий кандидат»
        // проверяется целиком, а следующий берётся, если первый удержан
        // (#2150).
        let mut candidate = None;
        for s in &list {
            if !self.eligible(s, now).await
                || self.held_by_live_job(s).await
                || self.held_by_unfinished_turn(s, now).await
                || self.held_by_compaction(s, now).await
            {
                continue;
            }
            candidate = Some(s);
            break;
        }
        let Some(target) = candidate else {
            return Ok(0);
        };
        let sessions = self.sessions.default();
        if self.recent_dreamer_limited(&list, &sessions).await {
            tracing::info!(event = "dreamer.rate_limit_held", target = %target.id,
                "Дример: свежая дример-сессия в usage-лимите — проход отложен без пинга (#3025)");
            return Ok(0);
        }
        let carrier = self.dreamer_carrier(target, &live).await?;
        if matches!(carrier, DreamerCarrier::Woke(_)) {
            self.actualize_dreamer_model(&sessions, carrier.session())
                .await?;
        }
        sessions
            .prompt(carrier.session(), &carrier.prompt(&target.id))
            .await?;
        self.state
            .mark_dreamer(&target.id, self.content_mark(target).await);
        // Финал шага 10 этого рана сверится на следующих тиках (#2826).
        self.state.set_dreamer_final(&target.id, false, 0);
        self.save_state();
        match &carrier {
            DreamerCarrier::Woke(session) => {
                tracing::info!(event = "dreamer.wakeup", target = %target.id, session = %session, "Повторный прогон — wakeup дример-сессии");
            }
            DreamerCarrier::Spawned(session) => {
                tracing::info!(event = "dreamer.spawned", target = %target.id, session = %session, "Dreamer spawned");
            }
        }
        Ok(1)
    }

    /// Seed-миграция посессионного пути (#2302/#2320), по образцу
    /// task_seed: первый полный тик новой версии помечает все живые
    /// сессии без метки пройденными без спавна (иначе ретро-бэклог
    /// штормит часами). Неполный скан seed откладывает — иначе сессии
    /// офлайн-исполнителя заштормили бы позже. Тик после seed идёт
    /// обычным путём.
    fn sessions_seed(&self, list: &[SessionInfo], list_complete: bool) {
        if !list_complete || self.state.dreamer_sessions_seeded() {
            return;
        }
        let mut rows = 0usize;
        for s in list {
            if self.state.dreamer_mark(&s.id).is_none() {
                self.state
                    .mark_dreamer(&s.id, DreamerMark::UpTo(s.updated_ms));
                rows += 1;
            }
        }
        self.state.mark_dreamer_sessions_seeded();
        self.save_state();
        tracing::info!(
            event = "dreamer.sessions_seeded",
            rows = rows,
            "Дример: существующие сессии помечены без спавна"
        );
    }

    /// Save сразу после метки дримера: спавн уже состоялся, откат
    /// невозможен — ошибка логируется паттерном state.save_failed
    /// тика (tick.rs), а не пробрасывается (#2320).
    pub(super) fn save_state(&self) {
        if let Err(e) = self.state.save() {
            tracing::error!(event = "state.save_failed", error = %e, "Failed to save dreamer state");
        }
    }

    // ===== Задачный ран (#1956): Done-строка → один ран по задаче =====

    /// Проход задачного рана: до одного действия за тик.
    /// Полнота скана судится по устройству доски (#3156): пакет сессии
    /// строки живёт на исполнителе её проекта; упавший чужой исполнитель
    /// (redmi) больше не блокирует задачные раны всех прочих досок
    /// вечно — метки не ставились, env-gc держал env по held_dream
    /// бессрочно. Кандидаты доски упавшего устройства пропускаются.
    async fn task_pass(
        &self,
        list: &[SessionInfo],
        live: &HashSet<String>,
        failed: &[String],
    ) -> UsecaseResult<bool> {
        let Some(deps) = &self.tasks else {
            return Ok(false);
        };
        if deps.boards.is_empty() {
            return Ok(false);
        }
        let now = self.clock.now_ms();
        let (rows, boards_ok) = self.read_task_rows(deps).await;
        if boards_ok {
            let live_rows: HashSet<String> = rows
                .iter()
                .map(|(bi, t)| row_key(&deps.boards[*bi], t.number()))
                .collect();
            deps.state.prune_task_dreams(&live_rows, now);
        }
        if !self.task_seed(deps, &rows, boards_ok, now) {
            return Ok(false);
        }
        // Сверка финала шага 10 уже запущенных ранов (#2826) — раньше
        // новых кандидатов: повтор оборванного рана важнее свежего.
        // Полнота скана нужна только вердикту carrier-gone (носитель вне
        // списка при деградации невидим, а не мёртв).
        if self
            .task_final_pass(deps, &rows, list, failed.is_empty())
            .await?
        {
            return Ok(true);
        }
        let mut deferred_boards: Vec<&str> = Vec::new();
        for cand in self.task_candidates(deps, &rows, now) {
            let b = &deps.boards[cand.board_idx];
            if failed.contains(&self.sessions.project_executor_name(&b.project)) {
                if !deferred_boards.contains(&b.board.as_str()) {
                    deferred_boards.push(b.board.as_str());
                }
                continue;
            }
            if self.try_task_run(deps, list, live, &cand, now).await? {
                return Ok(true);
            }
        }
        if !deferred_boards.is_empty() {
            tracing::info!(
                event = "dreamer.task_deferred_degraded",
                boards = ?deferred_boards,
                executors = ?failed,
                "Дример: задачные раны отложены — исполнитель доски недоступен"
            );
        }
        Ok(false)
    }

    /// Чтение досок задачного рана с изоляцией отказа (#1503, как у
    /// аналитика): одна упавшая доска не роняет контур, её строки ждут.
    /// Второй элемент — все доски прочитаны (условие prune и seed).
    async fn read_task_rows(&self, deps: &TaskDreamerDeps) -> (Vec<(usize, Task)>, bool) {
        let mut rows: Vec<(usize, Task)> = Vec::new();
        let mut boards_ok = true;
        for (bi, b) in deps.boards.iter().enumerate() {
            match deps.board.read_board(&b.board).await {
                Ok(tasks) => rows.extend(tasks.into_iter().map(|t| (bi, t))),
                Err(e) => {
                    boards_ok = false;
                    tracing::warn!(
                        event = "dreamer.board_failed",
                        board = %b.board,
                        error = %e,
                        "Дример: доска не прочитана — строки пропущены до следующего тика"
                    );
                }
            }
        }
        (rows, boards_ok)
    }

    /// Seed-миграция первого запуска: старые Done-строки помечаются
    /// пройденными без спавна (иначе шторм ретро-ранов). Ставится только
    /// при полном зрении: строка невидимой доски иначе станет штормом
    /// позже. false — этим тиком задачных действий нет.
    fn task_seed(
        &self,
        deps: &TaskDreamerDeps,
        rows: &[(usize, Task)],
        boards_ok: bool,
        now: u64,
    ) -> bool {
        if deps.state.seeded() {
            return true;
        }
        if !boards_ok {
            tracing::info!(
                event = "dreamer.seed_deferred",
                "Дример: seed задачного рана отложен — не все доски прочитаны"
            );
            return false;
        }
        let mut seeded = 0usize;
        for (bi, t) in rows {
            if t.status() == Status::Done {
                deps.state.mark_task_dream(
                    &row_key(&deps.boards[*bi], t.number()),
                    t.closed_at().unwrap_or(now),
                );
                seeded += 1;
            }
        }
        deps.state.mark_seeded();
        tracing::info!(
            event = "dreamer.tasks_seeded",
            rows = seeded,
            "Дример: существующие Done-строки помечены без спавна"
        );
        false
    }

    /// Done-строки, которым пора ран, в порядке старейших закрытий:
    /// очередь разгребается в порядке Done.
    fn task_candidates<'a>(
        &self,
        deps: &TaskDreamerDeps,
        rows: &'a [(usize, Task)],
        now: u64,
    ) -> Vec<TaskCandidate<'a>> {
        let mut candidates: Vec<TaskCandidate> = rows
            .iter()
            .filter(|(_, t)| t.status() == Status::Done)
            .filter_map(|(bi, t)| {
                let key = row_key(&deps.boards[*bi], t.number());
                task_due(deps.state.task_dream(&key), t.closed_at()).then(|| TaskCandidate {
                    board_idx: *bi,
                    task: t,
                    pos: t.closed_at().unwrap_or(now),
                })
            })
            .collect();
        candidates.sort_by_key(|c| c.pos);
        candidates
    }

    /// Одна попытка задачного рана по строке: пакет, удержания, носитель,
    /// промпт, метка. false — строка отложена (удержана) и проверяется
    /// следующая; пустой пакет ран не откладывает (#2286).
    async fn try_task_run(
        &self,
        deps: &TaskDreamerDeps,
        list: &[SessionInfo],
        live: &HashSet<String>,
        cand: &TaskCandidate<'_>,
        now: u64,
    ) -> UsecaseResult<bool> {
        let b = &deps.boards[cand.board_idx];
        let task = cand.task;
        let key = row_key(b, task.number());
        let package = task_package(list, &deps.boards, cand.board_idx, task);
        // Пустой пакет ран не отменяет (#2286/#2320): строка, исполненная
        // ручной сессией вне env, получает ран по карточке/PR/git —
        // промпт несёт явную клаузу пустого пакета.
        // Удержание: ход в полёте или живой фон любой сессии пакета.
        // Метка не ставится — строка ждёт следующего тика.
        if self.task_held(&package, now).await {
            return Ok(false);
        }
        let gateway = self.sessions.project(&b.project);
        if self.recent_dreamer_limited(list, &gateway).await {
            tracing::info!(event = "dreamer.rate_limit_held", row = %key,
                "Дример: свежая дример-сессия в usage-лимите — задачный ран отложен без пинга (#3025)");
            return Ok(false);
        }
        let carrier = self.task_carrier(deps, b, task, live).await?;
        let prompt = carrier.prompt(b, task, &package);
        if matches!(carrier, TaskCarrier::Woke(_)) {
            self.actualize_dreamer_model(&gateway, carrier.session())
                .await?;
        }
        gateway.prompt(carrier.session(), &prompt).await?;
        deps.state.mark_task_dream(&key, cand.pos);
        self.save_state();
        match &carrier {
            TaskCarrier::Woke(session) => tracing::info!(
                event = "dreamer.task_wakeup",
                row = %key,
                session = %session,
                sessions = package.len(),
                "Дример: повторный задачный ран — wakeup носителя"
            ),
            TaskCarrier::Spawned(session) => tracing::info!(
                event = "dreamer.task_spawned",
                row = %key,
                session = %session,
                sessions = package.len(),
                "Дример: задачный ран запущен"
            ),
        }
        Ok(true)
    }

    /// Сессия пакета не остановлена: ход в полёте или живой фон.
    async fn task_held(&self, package: &[SessionInfo], now: u64) -> bool {
        for s in package {
            if s.busy
                || self.held_by_live_job(s).await
                || self.held_by_unfinished_turn(s, now).await
                || self.held_by_compaction(s, now).await
            {
                return true;
            }
        }
        false
    }

    /// Носитель задачного рана (ADR-005 1:1 по строке): живой линк —
    /// wakeup той же дример-сессии; линк мёртв или отсутствует — спавн.
    /// Линк пишется ДО промпта: окно «create ok / prompt упал» не плодит
    /// сирот на следующем тике (осознанный предел, как у посессионного).
    async fn task_carrier(
        &self,
        deps: &TaskDreamerDeps,
        b: &DreamerBoard,
        task: &Task,
        live: &HashSet<String>,
    ) -> UsecaseResult<TaskCarrier> {
        let key = row_key(b, task.number());
        if let Some(id) = deps
            .state
            .task_dream(&key)
            .and_then(|d| d.dreamer)
            .filter(|id| live.contains(id))
        {
            return Ok(TaskCarrier::Woke(id));
        }
        let sm = self
            .models
            .peak_model_for_agent(Agent::Dreamer, self.peak.holds(self.clock.utc_minute()));
        let spec = SessionSpec {
            directory: b.checkout.clone(),
            title: format!("{} дример #{}", Agent::Dreamer.emoji(), task.number()),
            custom_agent: None,
            agent: AgentSlot::Role(Agent::Dreamer),
            model: sm.model,
            variant: sm.variant,
            bootstrap: false,
        };
        let fb = self.models.fallback_for_agent(Agent::Dreamer);
        let session = crate::spawn_models::create_session_with_fallback(
            &self.sessions.project(&b.project),
            &spec,
            fb.as_ref(),
        )
        .await?;
        deps.state.link_task_dreamer(&key, &session);
        Ok(TaskCarrier::Spawned(session))
    }

    /// Кандидат пост-обработки: финал + реальная работа (токены > 0,
    /// не пустышки) + idle ≥ crate::runtime_values::dreamer_idle_ms() + не сайдкар-агент + свежесть против
    /// watermark (#1306): UpTo-позиция ниже активности — сессия снова
    /// кандидат (revival); Forever — вечный скип. `UpTo` — предфильтр (#2961).
    pub(super) fn is_fresh_candidate(&self, s: &SessionInfo, now: u64) -> bool {
        // Дефансивный busy-гард (#2150): outcome — атрибут ПОСЛЕДНЕГО
        // завершённого хода, при новом не очищается. У opencode свежий
        // busy несовместим с idle-порогом ниже, поэтому рабочий признак —
        // хвост с tool-calls (held_by_unfinished_turn).
        if s.busy {
            return false;
        }
        if s.outcome.is_empty() || s.total_tokens == 0 {
            return false;
        }
        // Idle-порог — [pipeline] dreamer_idle_ms (uwuwu#1798).
        if now.saturating_sub(s.updated_ms) <= crate::runtime_values::dreamer_idle_ms() {
            return false;
        }
        // Горизонт возраста (#2302/#2320): старше dreamer_max_age_ms —
        // не кандидат независимо от метки (мёртвый хвост без возобновления
        // не воскрешаем). Отказа предиката молчат по образцу остальных.
        if now.saturating_sub(s.updated_ms) > crate::runtime_values::dreamer_max_age_ms() {
            return false;
        }
        if naming::parse_agent(&s.agent)
            .map(|a| SKIP_AGENTS.contains(&a))
            .unwrap_or(false)
        {
            return false;
        }
        // Сессия задачи дримится только задачным раном по Done (#1956,
        // заказ владельца 10.12.2026): посессионно остаются сессии вне
        // задач (кроны, чат владельца). Дочерние агенты крона/чата — не
        // самостоятельные источники: их работа входит в родителя, каждый
        // такой ребёнок плодил отдельный 🌙-ран (слово владельца
        // «на дочек нахуй», 10.12).
        if self.task_of_session(s).is_some() || s.parent_id.is_some() {
            return false;
        }
        match self.state.dreamer_mark(&s.id) {
            None => true,
            Some(DreamerMark::Forever) => false,
            Some(DreamerMark::UpTo(pos)) => s.updated_ms > pos,
        }
    }

    /// Номер задачи, которой принадлежит сессия (для сужения посессионного
    /// пути), либо None для сессии вне задач. Директория env решает первой,
    /// тайтл `#N …` — когда локация не сообщена.
    fn task_of_session(&self, s: &SessionInfo) -> Option<u64> {
        let deps = self.tasks.as_ref()?;
        if let Some((_, n)) = env_task(&s.directory, &deps.boards) {
            return Some(n);
        }
        title_task(&s.title)
    }

    /// Живой фоновый джоб (#2150, прецедент #1823): джоб моложе горизонта
    /// держит сессию, джоб старше горизонта не запирает пост-обработку.
    /// Та же ручка и тот же горизонт, что в сталл-детекте. Отказ пробы —
    /// fail-open с warn-событием: проба улучшение, а не зависимость, но
    /// отказ не маскируется под тихий «джобов нет».
    async fn held_by_live_job(&self, s: &SessionInfo) -> bool {
        match self.sessions.background_busy_any(&s.id).await {
            Ok(Some(age)) if age < crate::runtime_values::stall_job_horizon_ms() => {
                tracing::info!(
                    event = "dreamer.live_job_skip",
                    target = %s.id,
                    job_age_min = age / 60_000,
                    "Живой фоновый джоб — пост-обработка отложена"
                );
                true
            }
            Ok(_) => false,
            Err(e) => {
                tracing::warn!(
                    event = "dreamer.job_probe_failed",
                    target = %s.id,
                    error = %e,
                    "Проба живых джобов недоступна — сессия берётся (fail-open)"
                );
                false
            }
        }
    }

    /// Ход с тулой в полёте (#2150) — признак, который переживает тишину:
    /// `busy` исполнителя гаснет вместе с `time.updated` через 30 минут,
    /// а хвост сообщения с `finish=tool-calls` остаётся до конца шага.
    /// Оборванный маркер старше горизонта не запирает пост-обработку.
    /// Отказ пробы — fail-open с warn-событием, как у пробы джобов.
    async fn held_by_unfinished_turn(&self, s: &SessionInfo, now: u64) -> bool {
        match self.sessions.last_assistant_reply_any(&s.id).await {
            Ok(Some(reply)) => {
                let in_flight = !reply.is_latest
                    || !reply.finished
                    || reply.finish.as_deref() == Some("tool-calls");
                // для свежего промпта поверх старого ответа возраст идёт
                // от промпта (time.updated), а не от прошлого assistant —
                // иначе сессия раньше времени перестанет удерживаться.
                let since = if reply.is_latest {
                    reply.created_ms
                } else {
                    s.updated_ms
                };
                if in_flight && now.saturating_sub(since) < TURN_STALE_MS {
                    tracing::info!(
                        event = "dreamer.turn_in_flight_skip",
                        target = %s.id,
                        finish = ?reply.finish,
                        age_min = now.saturating_sub(since) / 60_000,
                        "Ход с тулой в полёте — пост-обработка отложена"
                    );
                    return true;
                }
                false
            }
            Ok(None) => false,
            Err(e) => {
                tracing::warn!(
                    event = "dreamer.turn_probe_failed",
                    target = %s.id,
                    error = %e,
                    "Проба хода недоступна — сессия берётся (fail-open)"
                );
                false
            }
        }
    }

    /// Running-компакция сессии (#2271 срез B, #2234): compaction-сообщение
    /// журнала — последнее над финальным ответом, поэтому проба хода его
    /// не видит, а дример иначе спавнил поверх идущей компакции и та
    /// терялась. Маркер моложе `TURN_STALE_MS` держит; старше — оборванный
    /// ход, сессия берётся. Отказ пробы — fail-open с warn, как у соседних.
    async fn held_by_compaction(&self, s: &SessionInfo, now: u64) -> bool {
        match self.sessions.compaction_running_any(&s.id).await {
            Ok(Some(started)) if now.saturating_sub(started) < TURN_STALE_MS => {
                tracing::info!(
                    event = "dreamer.compaction_running_skip",
                    target = %s.id,
                    age_min = now.saturating_sub(started) / 60_000,
                    "Running-компакция — пост-обработка отложена"
                );
                true
            }
            Ok(_) => false,
            Err(e) => {
                tracing::warn!(
                    event = "dreamer.compaction_probe_failed",
                    target = %s.id,
                    error = %e,
                    "Проба компакции недоступна — сессия берётся (fail-open)"
                );
                false
            }
        }
    }

    /// Носитель посессионного прогона (ADR-005 1:1): живой линк — wakeup
    /// существующей дример-сессии; линк мёртв или отсутствует — спавн нового
    /// носителя и связка в state (#1306).
    async fn dreamer_carrier(
        &self,
        target: &SessionInfo,
        live: &HashSet<String>,
    ) -> UsecaseResult<DreamerCarrier> {
        if let Some(id) = self
            .state
            .dreamer_session(&target.id)
            .filter(|id| live.contains(id))
        {
            return Ok(DreamerCarrier::Woke(id));
        }
        let sm = self
            .models
            .peak_model_for_agent(Agent::Dreamer, self.peak.holds(self.clock.utc_minute()));
        let spec = SessionSpec {
            directory: self.checkout.clone(),
            title: format!(
                "{} дример {}",
                Agent::Dreamer.emoji(),
                &target.id[..12.min(target.id.len())]
            ),
            custom_agent: None,
            agent: AgentSlot::Role(Agent::Dreamer),
            model: sm.model,
            variant: sm.variant,
            bootstrap: false,
        };
        let fb = self.models.fallback_for_agent(Agent::Dreamer);
        let session = crate::spawn_models::create_session_with_fallback(
            &self.sessions.default(),
            &spec,
            fb.as_ref(),
        )
        .await?;
        self.state.link_dreamer_session(&target.id, &session);
        Ok(DreamerCarrier::Spawned(session))
    }
}

/// Кандидат задачного рана: строка доски и позиция её Done-цикла.
struct TaskCandidate<'a> {
    board_idx: usize,
    task: &'a Task,
    pos: u64,
}

/// Ключ метки задачного рана: доска + номер строки (номер уникален только
/// в пределах issue-пространства доски — #1812).
pub(super) fn row_key(b: &DreamerBoard, number: u64) -> String {
    format!("{}#{}", b.board, number)
}

/// Пора ли строке задачный ран: метки нет — да; метка есть — только новое
/// закрытие (closed_at больше позиции прошлого рана). Строка Done без даты
/// закрытия после рана не переигрывается: дата не появится задним числом,
/// кроме как от реопена, а реопен принесёт closed_at больше метки.
pub(super) fn task_due(mark: Option<TaskDream>, closed_at: Option<u64>) -> bool {
    match mark {
        None => true,
        Some(d) => closed_at.is_some_and(|c| c > d.pos),
    }
}

/// Задачный ран Done-цикла ещё не отработал — общий предикат дримера и
/// env-gc (слово владельца 10.12: очистка только после дримера). До
/// seed-миграции меток не существует по определению, поэтому env-gc
/// держится только когда seed уже прошёл (иначе первый запуск подвесил бы
/// весь снос).
pub fn task_dream_pending(mark: Option<TaskDream>, closed_at: Option<u64>) -> bool {
    task_due(mark, closed_at)
}

/// Сессии задачи: живые сессии её env/тайтла + ячейки строки (сессия могла
/// быть снята переходом с доски, но остаться в env). Пустышки (0 токенов,
/// без финала) в пакет не идут. Сайдкар-агенты (дример, аналитик) не
/// источники опыта.
pub(super) fn task_package(
    list: &[SessionInfo],
    boards: &[DreamerBoard],
    bi: usize,
    task: &Task,
) -> Vec<SessionInfo> {
    let b = &boards[bi];
    let mut out: Vec<SessionInfo> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let usable = |s: &SessionInfo| {
        s.total_tokens > 0
            && !s.outcome.is_empty()
            && !naming::parse_agent(&s.agent)
                .map(|a| SKIP_AGENTS.contains(&a))
                .unwrap_or(false)
    };
    for s in list {
        if !usable(s) || !belongs(s, boards, b, task.number()) {
            continue;
        }
        if seen.insert(s.id.clone()) {
            out.push(s.clone());
        }
    }
    for slot in Slot::ALL {
        let Some(id) = task.session_of(slot) else {
            continue;
        };
        let Some(s) = list.iter().find(|s| s.id == id) else {
            continue;
        };
        if usable(s) && seen.insert(s.id.clone()) {
            out.push(s.clone());
        }
    }
    out
}

/// Сессия принадлежит строке `number` доски `b`: директория под env строки
/// (первой матчится доска владельца env-корня), иначе тайтл `#N …`.
fn belongs(s: &SessionInfo, boards: &[DreamerBoard], b: &DreamerBoard, number: u64) -> bool {
    if let Some((bi, n)) = env_task(&s.directory, boards) {
        return n == number && boards[bi].board == b.board;
    }
    title_task(&s.title) == Some(number)
}

/// Номер строки из директории сессии: `{env_root}/{N}[/…]` (env_root из
/// [[project]], разделители / и \\). None — директория вне раскладки env.
fn env_task(dir: &str, boards: &[DreamerBoard]) -> Option<(usize, u64)> {
    for (i, b) in boards.iter().enumerate() {
        let root = b.env_root.trim_end_matches(['/', '\\']);
        if root.is_empty() {
            continue;
        }
        let Some(rest) = dir.strip_prefix(root) else {
            continue;
        };
        let Some(rest) = rest.strip_prefix('/').or_else(|| rest.strip_prefix('\\')) else {
            continue;
        };
        let seg = rest.split(['/', '\\']).next().unwrap_or("");
        if let Ok(n) = seg.parse::<u64>() {
            return Some((i, n));
        }
    }
    None
}

/// Номер строки из тайтла конвейерной сессии: `#N <эмодзи> <тайтл>`
/// (session_title, actions.rs) или `bootstrap #N …`.
fn title_task(title: &str) -> Option<u64> {
    let t = title.strip_prefix("bootstrap ").unwrap_or(title);
    let rest = t.strip_prefix('#')?;
    let (num, _) = rest.split_once(' ')?;
    num.parse().ok()
}

/// Носитель дрим-прогона: существующая дример-сессия или новая.
///
/// Линк нового носителя пишется **до** доставки промпта: в окне
/// «create ok / prompt упал» следующий тик по живому линку шлёт
/// repeat-промпт носителю без прошлого дрима. Осознанный предел
/// (ревью #1306, common): прогон корректен — методичку несёт агент-деф
/// dreamer (AgentSlot::Role), текст лишь неточен про «после прошлого
/// дрима»; инвариант 1:1 при ретрае сохранён. Альтернатива «линк после
/// успешного промпта» отклонена: падение prompt оставляло спавн-сироту
/// без линка — систематические отказы плодили бы дример-сессии.
enum DreamerCarrier {
    /// Линк жив — wakeup повторным прогоном (контекст дедупа сохранён).
    Woke(String),
    /// Первый прогон или прежний носитель умер — новый спавн.
    Spawned(String),
}

/// Носитель задачного рана: та же 1:1-модель по строке доски.
enum TaskCarrier {
    Woke(String),
    Spawned(String),
}

impl TaskCarrier {
    fn session(&self) -> &str {
        match self {
            TaskCarrier::Woke(id) | TaskCarrier::Spawned(id) => id,
        }
    }

    /// Промпт рана: новый носитель получает полный пакет, повторный —
    /// дельту по строке (методичка и контекст дедупа уже в сессии).
    fn prompt(&self, b: &DreamerBoard, task: &Task, package: &[SessionInfo]) -> String {
        match self {
            TaskCarrier::Woke(_) => task_repeat_prompt(b, task, package),
            TaskCarrier::Spawned(_) => task_run_prompt(b, task, package),
        }
    }
}

impl DreamerCarrier {
    fn session(&self) -> &str {
        match self {
            DreamerCarrier::Woke(id) | DreamerCarrier::Spawned(id) => id,
        }
    }

    /// Wakeup-промпт «повторный прогон» для существующей сессии несёт
    /// только дельту (методичка и контекст дедупа уже в ней, ADR-005);
    /// новый носитель получает полный промпт пост-обработки.
    fn prompt(&self, target: &str) -> String {
        match self {
            DreamerCarrier::Woke(_) => repeat_prompt(target),
            DreamerCarrier::Spawned(_) => dreamer_prompt(target),
        }
    }
}

fn dreamer_prompt(target: &str) -> String {
    format!(
        "Post-processing of a finished session {target}.\n\
         Methodology: agents/dreamer.md (loaded by opencode as your agent definition).\n\
         Read the session: uwuwu_session_export {{session: \"{target}\", compact: true}}\n\
         Act per that methodology; the outcome — one brief line.",
    )
}

/// Wakeup-промпт повторного прогона (ADR-005): сессия дополнилась после
/// позиции прошлого дрима (последнее событие журнала, #2961) — дример-сессия
/// уже несёт методичку и контекст дедупа, промпт несёт только факт дельты.
fn repeat_prompt(target: &str) -> String {
    format!(
        "Repeat run: session {target} gained new messages after the previous dream.\n\
         Re-read the export (uwuwu_session_export {{session: \"{target}\", compact: true}}) and process only the delta.\n\
         Methodology: agents/dreamer.md. Outcome — one brief line.",
    )
}

/// Дампы пакета: по одной команде экспорта на сессию (форма MCP-вызова
/// методички; dreamer читает их в Code Mode).
pub(super) fn dump_lines(package: &[SessionInfo]) -> String {
    package
        .iter()
        .map(|s| {
            format!(
                "- uwuwu_session_export {{session: \"{}\", compact: true}}\n",
                s.id
            )
        })
        .collect()
}

/// Клауза пустого пакета (#2286/#2320): атрибутированных дампов нет,
/// работа идёт по карточке задачи, PR и git-состоянию.
pub(super) fn empty_package_clause() -> &'static str {
    "No attributed session dumps for this task (empty package): work from the task card, the PR cell, and git state instead.\n"
}

/// Промпт задачного рана (#1956): пакет сессий + тело задачи как рамка.
fn task_run_prompt(b: &DreamerBoard, task: &Task, package: &[SessionInfo]) -> String {
    let dumps = if package.is_empty() {
        empty_package_clause().to_string()
    } else {
        dump_lines(package)
    };
    format!(
        "Task run: task #{number} «{title}» (board «{board}», project {project}) is Done.\n\
         Read the task card: uwuwu_task_get {{number: {number}, project: \"{project}\"}} (the body is the chronology frame; the PR cell is in the row).\n\
         Read every session of the task (one export per session):\n{dumps}\
         Methodology: agents/dreamer.md (loaded by opencode as your agent definition) — task run: steps 1-3 and 5-8; step 4 transfers the body's requirement records only after the AS-IS fact.\n\
         cwd: the project master checkout (the task env is demolished).\n\
         Outcome: one brief line.",
        number = task.number(),
        title = task.title(),
        board = b.board,
        project = b.project,
        dumps = dumps,
    )
}

/// Повтор задачного рана без финальной строки шага 10 (uwuwu#2826):
/// предыдущий ход оборвался («Received» и т.п.) и ничего не записал —
/// носитель переделывает ран целиком, а не «только дельту».
pub(super) fn task_no_final_prompt(
    b: &DreamerBoard,
    task: &Task,
    package: &[SessionInfo],
    snippet: &str,
) -> String {
    let dumps = if package.is_empty() {
        empty_package_clause().to_string()
    } else {
        dump_lines(package)
    };
    format!(
        "Retry task run: the previous dream run of task #{number} «{title}» (board «{board}», project {project}) ended without the mandatory final line of step 10 (agents/dreamer.md); last reply: \"{snippet}\". That run recorded nothing. Redo the run now — re-read the card and the sessions, perform the transfer per methodology, and finish with exactly one step-10 line: «записал: …», «окружение: …», «нечего взять» or «вики недоступна: <причина>».\n\
         - uwuwu_task_get {{number: {number}, project: \"{project}\"}}\n{dumps}\
         Methodology: agents/dreamer.md. Outcome — one brief line.",
        number = task.number(),
        title = task.title(),
        board = b.board,
        project = b.project,
        dumps = dumps,
        snippet = snippet,
    )
}

/// Повтор посессионного рана без финальной строки шага 10 (uwuwu#2826).
pub(super) fn session_no_final_prompt(target: &str, snippet: &str) -> String {
    format!(
        "Retry run: the previous dream run of session {target} ended without the mandatory final line of step 10 (agents/dreamer.md); last reply: \"{snippet}\". That run recorded nothing. Redo it now — re-read the export (uwuwu_session_export {{session: \"{target}\", compact: true}}), process the session per methodology, and finish with exactly one step-10 line: «записал: …», «окружение: …», «нечего взять» or «вики недоступна: <причина>».\n\
         Methodology: agents/dreamer.md. Outcome — one brief line.",
    )
}

/// Повторный задачный ран (ADR-005): строка закрыта снова после прошлого
/// дрима — носитель уже несёт методичку, промпт называет дельту.
fn task_repeat_prompt(b: &DreamerBoard, task: &Task, package: &[SessionInfo]) -> String {
    let dumps = if package.is_empty() {
        empty_package_clause().to_string()
    } else {
        dump_lines(package)
    };
    format!(
        "Repeat task run: task #{number} «{title}» was closed again at a newer position (board «{board}», project {project}).\n\
         Re-read the card and the sessions, process only the delta:\n\
         - uwuwu_task_get {{number: {number}, project: \"{project}\"}}\n{dumps}\
         Methodology: agents/dreamer.md. Outcome — one brief line.",
        number = task.number(),
        title = task.title(),
        board = b.board,
        project = b.project,
        dumps = dumps,
    )
}
