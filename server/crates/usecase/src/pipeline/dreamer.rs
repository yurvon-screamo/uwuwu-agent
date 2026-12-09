//! Дример: пост-обработка уснувших сессий (REST-only, без opencode.db —
//! решение #1133). Инвариант: 1 рабочая сессия = 1 дример-сессия;
//! маркер обработки — watermark (revival ниже делает сессию кандидатом
//! снова, #1306), вечный скип — только не-источники опыта (боты).
use crate::error::UsecaseResult;
use crate::naming;
use crate::ports::{Clock, DreamerMark, SessionInfo, SessionSpec, TickStateStore};
use crate::router::SessionRouter;
use crate::spawn_models::SpawnModels;
use std::sync::Arc;
use uwuwu_domain::{Agent, AgentSlot, PeakWindow};

// Idle-порог и дневной кап — [pipeline] dreamer_idle_ms / dreamer_day_cap
// (uwuwu#1798).

/// Страховка от вечного маркера `tool-calls` после оборванного хода:
/// глубокий прогон может длиться часами, но маркер старше горизонта
/// уже не удерживает пост-обработку (прецедент зомби-гарда session_busy).
const TURN_STALE_MS: u64 = 6 * 60 * 60_000;

/// Агенты, чьи сессии не являются «рабочими» для дримера.
const SKIP_AGENTS: [Agent; 3] = [Agent::Dreamer, Agent::Analyst, Agent::AnalystReviewer];

pub struct DreamerUseCase {
    /// Роутер «проект → executor» (#1203): скан сессий — strict union
    /// (busy-учёт капа и alive-гвард — решения по агрегату, #1203/#1231),
    /// собственный спавн — дефолтный исполнитель.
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
}

impl DreamerUseCase {
    /// Один проход: до одного дрим-действия за тик (спавн нового носителя
    /// или wakeup существующего — ADR-005 1:1). Капы (директива
    /// владельца 15.11): ≤1 живого дримера, ≤24/день, цели — только
    /// сессии с финалом И реальной работой (токены > 0, не пустышки).
    pub async fn tick(&self) -> UsecaseResult<usize> {
        let now = self.clock.now_ms();
        // Деградация по исполнителю (#1450): busy-учёт капа и alive-гвард
        // по живому union — отказ одного исполнителя дримера не
        // останавливает (пост-обработка догоняет на следующем тике).
        let (list, failed) = self.sessions.list_sessions_reachable().await;
        if !failed.is_empty() {
            tracing::warn!(
                event = "dreamer.list_degraded",
                executors = ?failed,
                "Дример: часть исполнителей недоступна — по живому union, prune отложен"
            );
        }
        // Гигиена state сразу после живого скана и ДО гвардов (#1306):
        // день с исчерпанным капом гигиену не пропускает — записи
        // умерших сессий не копятся. Полное зрение — условие prune
        // (#1450, ревью): частичный список снёс бы записи сессий, живых
        // на офлайн-исполнителе; пауза на время деградации откладывает
        // гигиену и записей ЖИВОГО исполнителя — рост ограничен окном
        // отказа, догоняет при возврате полного зрения.
        let live: std::collections::HashSet<String> = list.iter().map(|s| s.id.clone()).collect();
        if failed.is_empty() {
            self.state.prune_dreamer(&live);
        }
        // Peak-окно держит дрим-действия целевого провайдера (#2113): модель
        // дримера — та же, что у спавна носителя; чужие провайдеры работают
        // в окне. Гейт считается временем каждого тика: отложенного носителя
        // нет, кандидат остаётся и обрабатывается после конца окна. Гигиена
        // state выше уже сделана — пик не копит мёртвые записи.
        let dreamer_model = self.models.for_agent(Agent::Dreamer);
        if crate::spawn_models::peak_applies(&dreamer_model, self.models.peak_provider())
            && self.peak.holds(self.clock.utc_minute())
        {
            tracing::info!(
                event = "dreamer.deferred_peak",
                model = %format!("{}/{}", dreamer_model.model.provider(), dreamer_model.model.id()),
                "Дрим-действия отложены: peak-окно провайдера"
            );
            return Ok(0);
        }
        // ≤1 живого дримера — busy-признак (ход в полёте, #1231): outcome
        // при новом ходе не очищается, дубль-дример на 2+ ходе был незаметен
        if crate::router::has_busy_agent(&list, Agent::Dreamer) {
            tracing::debug!(event = "dreamer.alive_skip", "Живой дример — спавна нет");
            return Ok(0);
        }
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
        // дневной кап (сутки JST — канон расписаний)
        let day_key = jst_day_key(now);
        let today = self.state.dreamer_day_spawns(&day_key);
        if today >= crate::runtime_values::dreamer_day_cap() {
            tracing::debug!(
                event = "dreamer.day_cap",
                today,
                cap = crate::runtime_values::dreamer_day_cap(),
                "Дневной кап"
            );
            return Ok(0);
        }
        // Последовательный обход вместо `find`: живой джоб и ход с тулой —
        // асинхронные пробы, поэтому «первый подходящий кандидат»
        // проверяется целиком, а следующий берётся, если первый удержан
        // (#2150).
        let mut candidate = None;
        for s in &list {
            if !self.is_fresh_candidate(s, now)
                || self.held_by_live_job(s).await
                || self.held_by_unfinished_turn(s, now).await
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
        let carrier = self.dreamer_carrier(target, &live).await?;
        sessions
            .prompt(carrier.session(), &carrier.prompt(&target.id))
            .await?;
        self.state
            .mark_dreamer(&target.id, DreamerMark::UpTo(target.updated_ms));
        self.state.mark_dreamer_spawn(&day_key);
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

    /// Кандидат пост-обработки: финал + реальная работа (токены > 0,
    /// не пустышки) + idle ≥ crate::runtime_values::dreamer_idle_ms() + не сайдкар-агент + свежесть против
    /// watermark (#1306): UpTo-позиция ниже активности — сессия снова
    /// кандидат (revival); Forever — вечный скип (боты).
    fn is_fresh_candidate(&self, s: &SessionInfo, now: u64) -> bool {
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
        if now.saturating_sub(s.updated_ms) <= crate::runtime_values::dreamer_idle_ms() {
            return false;
        }
        if naming::parse_agent(&s.agent)
            .map(|a| SKIP_AGENTS.contains(&a))
            .unwrap_or(false)
        {
            return false;
        }
        match self.state.dreamer_mark(&s.id) {
            None => true,
            Some(DreamerMark::Forever) => false,
            Some(DreamerMark::UpTo(pos)) => s.updated_ms > pos,
        }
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

    /// Носитель прогона (ADR-005 1:1): живой линк — wakeup существующей
    /// дример-сессии; линк мёртв или отсутствует — спавн нового носителя
    /// и связка в state (#1306).
    async fn dreamer_carrier(
        &self,
        target: &SessionInfo,
        live: &std::collections::HashSet<String>,
    ) -> UsecaseResult<DreamerCarrier> {
        if let Some(id) = self
            .state
            .dreamer_session(&target.id)
            .filter(|id| live.contains(id))
        {
            return Ok(DreamerCarrier::Woke(id));
        }
        let sm = self.models.for_agent(Agent::Dreamer);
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
        let session = self.sessions.default().create_session(&spec).await?;
        self.state.link_dreamer_session(&target.id, &session);
        Ok(DreamerCarrier::Spawned(session))
    }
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

/// Ключ суток JST (YYYY-MM-DD) для дневного капа (pub(crate) — тесты капа).
pub(crate) fn jst_day_key(ms: u64) -> String {
    let secs = ms / 1000 + 9 * 3600;
    let (y, mo, da) = uwuwu_domain::civil_from_days((secs / 86400) as i64);
    format!("{y:04}-{mo:02}-{da:02}")
}

fn dreamer_prompt(target: &str) -> String {
    format!(
        "Post-processing of a finished session {target}.\n\
         Methodology: agents/dreamer.md (loaded by opencode as your agent definition).\n\
         Read the session: uwuwu_session_export {{session: \"{target}\"}}\n\
         Act per that methodology; the outcome — one brief line.",
    )
}

/// Wakeup-промпт повторного прогона (ADR-005): сессия дополнилась после
/// позиции прошлого дрима — дример-сессия уже несёт методичку и контекст
/// дедупа, промпт несёт только факт дельты.
fn repeat_prompt(target: &str) -> String {
    format!(
        "Repeat run: session {target} gained new messages after the previous dream.\n\
         Re-read the export (uwuwu_session_export {{session: \"{target}\"}}) and process only the delta.\n\
         Methodology: agents/dreamer.md. Outcome — one brief line.",
    )
}
