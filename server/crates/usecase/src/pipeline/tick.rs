//! Тик конвейера: чтение досок → домен решает → гейты → исполнение
//! через порты. Оркестрация знает слова (логи/промпты) — домен нет.

use super::actions::{AutomergeOutcome, LostAct, WakeAct};
use super::stall_gates::{StallAct, TurnBoundKey, TurnReturnRecord};
use crate::error::{UsecaseError, UsecaseResult};
use crate::naming;
use crate::ports::{Clock, MasterCiProbe, PrGateway, QuotaProbe, TaskBoardRepo, TickStateStore};
use crate::router::{Gateway, SessionRouter};
use crate::spawn_models::SpawnModels;
use crate::TaskWriter;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use uwuwu_domain::{
    decide, gate_with_high_bypass, spawn_guard, Action, Agent, Awaits, Gate, LoopOutcome, Priority,
    ReviewRoundStep, SessionSighting, Slot, SpawnGuard, SpawnLoop, SpawnPolicy, Status, Task,
};

/// Режим конвейера: observe — только решения в лог; live — исполнение.
mod delivery;
pub(crate) mod master_ci;
mod observe;
mod preempt;
mod preempt_continue;
mod review;
mod row;
mod run;
mod run_log;
mod run_pool;
mod spawn;
mod spawn_apply;
mod state;
mod tester_gate;
mod types;

pub(crate) use row::{RowContext, RowEffects, RowView, SpawnAttempt};
pub(crate) use state::{
    collect_candidates, question_live_rows, CupGate, PreemptCandidate, PreemptPool, SpawnHold,
};
pub use types::{BoardPlan, Mode, TickOutcome, TickPlan};

// Полоса отказов пробы и порог потерянных доставок читаются из `[pipeline]`
// через runtime_values (uwuwu#1798); прежние константы сняты.

/// Оркестратор тика: порты внедряются извне (композиция в uwuwu-server).
pub struct TickUseCase {
    pub board: Arc<dyn TaskBoardRepo>,
    /// Роутер «проект → executor»: спавны/будильники — гейтвей проекта.
    pub sessions: Arc<SessionRouter>,
    pub prs: Arc<dyn PrGateway>,
    pub clock: Arc<dyn Clock>,
    pub state: Arc<dyn TickStateStore>,
    pub models: Arc<SpawnModels>,
    /// ms старта процесса сервера: эскалация сталла требует пингов,
    /// доставленных в текущем процессе — раунд из-под рестарта
    /// недействителен (инцидент 18.11 #1281: persisted каунтеры volume
    /// переживают пересоздание контейнера, парковка по чужому раунду).
    pub boot_ms: u64,
    /// Проба квоты подписки провайдера (#1477): гейт лимитной тишины —
    /// простой ходов из-за исчерпания окна не эскалируется. None — off
    /// ([quota] нет в конфиге); Err пробы — старая механика немедленно
    /// (проба улучшение, не зависимость).
    pub quota: Option<Arc<dyn QuotaProbe>>,
    /// Watcher красного master (uwuwu#2492): None любого из пары —
    /// проход инертен (safe default композиции и тестов).
    pub master_ci: Option<Arc<dyn MasterCiProbe>>,
    pub writer: Option<Arc<dyn TaskWriter>>,
    /// Подряд идущие 429-отказы доставки по (доска, задача, слот)
    /// (#2739): рантайм-состояние процесса, рестарт не страшен
    /// (порог заново). Живая сессия при streak >= порога
    /// актуализируется на фолбэк-модель алиаса перед промптом.
    pub rate_limit_streaks: std::sync::Mutex<std::collections::HashMap<(String, u64, String), u32>>,
    /// Сессии, уже продолженные пик-фолбэком в текущем окне (#2745):
    /// отбор пик-жертв смотрит на основную модель карты, поэтому без
    /// этого множества переключённая на резерв сессия абортилась бы
    /// каждый тик. Очищается при первом тике вне окна.
    pub peak_continued_sessions: std::sync::Mutex<std::collections::HashSet<String>>,
    /// Активный фолбэк после терминального 429 хода в журнале сессии
    /// (#2786): (доска, задача, слот) → маркер отказа и срок удержания.
    /// Цель актуализации модели — фолбэк-модель алиаса, пока запись жива.
    pub rate_limit_fallbacks: std::sync::Mutex<
        std::collections::HashMap<
            (String, u64, String),
            super::rate_limit_recovery::RateLimitFallback,
        >,
    >,
    /// Граница возвратов мёртвого хода (#2793): (доска, задача, слот,
    /// статус) → обработанная смерть и число доставок в эпизоде.
    /// Память процесса: рестарт сбрасывает карту, эпизод стартует с
    /// нуля — мёртвый ход после рестарта снова получает до двух
    /// возвратов до парковки (деградация к повторным возвратам, как у
    /// `rate_limit_fallbacks`; не к парковке).
    pub turn_returns: std::sync::Mutex<std::collections::HashMap<TurnBoundKey, TurnReturnRecord>>,
}

/// Порог подряд идущих 429-отказов доставки живой сессии, после
/// которого актуализация модели уходит на фолбэк алиаса (#2739):
/// один 429 — транзиентный шум провайдера, два подряд — модель
/// реально недоступна, сессия переводится на резерв.
pub(crate) const RATE_LIMIT_FALLBACK_THRESHOLD: u32 = 2;

/// Лимит автоматических возвратов мёртвого хода в одном эпизоде
/// сталл-раунда (#2793): собственное значение, не настройка пингов.
/// Та же смерть повторно или `count >= MAX_TURN_RETURNS` — парковка.
pub(crate) const MAX_TURN_RETURNS: u32 = 2;

impl TickUseCase {
    pub async fn run(&self, plan: &TickPlan) -> UsecaseResult<TickOutcome> {
        let mut out = TickOutcome::default();
        let mut boards = self.run_read_boards(plan, &mut out).await?;
        let enrich_failed = self.run_enrich(&mut boards).await;
        // Гигиена контура вопросов (#2007): записи закрытых вопросов старше
        // TTL, счётчики/индекс адресованных — по уходу строки с досок.
        // Строки читаются до collect_candidates: тот дренирует снапшот.
        // Неполное зрение — prune не ходит: отказ чтения одной доски (#1503)
        // выкинул бы её строки из live, и гигиена снесла бы открытые вопросы,
        // кап и индекс адресованных целой доски. Канон репо: analyst.rs и
        // dreamer.rs («полное зрение — условие prune»).
        if let Some(live) = question_live_rows(&boards, &out.boards_failed) {
            self.state.prune_questions(&live);
        }
        let scan = self.run_scan(&boards, &mut out).await;
        let (preempt_pool, row_sessions) = self.run_preempt_row_victims(&boards, &scan.scan);
        self.run_preempt_nonrow_victims(&preempt_pool, &row_sessions, &scan.per_exec);
        let global_active: usize = if scan.any_ok {
            scan.scan.iter().filter(|s| s.busy).count()
        } else {
            scan.fallback_active
        };
        out.sessions_busy = global_active;
        // Счётчик капа — один на весь тик, общий для всех досок (#1244):
        // спавн одной доски занимает слот глобального капа, следующая
        // доска видит занятость через ссылку
        let mut active_now = global_active;
        // Глобальная очередь кандидатов (#1586) строится до обхода досок;
        // дебаг-гейт одной строки (мок-E2E) — UWUWU_ONLY_TASK=<number>.
        let only = std::env::var("UWUWU_ONLY_TASK")
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok());
        let now = self.clock.utc_minute();
        let now_ms = self.clock.now_ms();
        let peak_victims = self.run_peak_victims(plan, &boards, &scan.scan, only, now);
        self.peak_abort_pass(&peak_victims, &preempt_pool, &mut active_now, &mut out)
            .await;
        // Watcher красного master (uwuwu#2492): до обхода строк и до
        // дренирования снапшота кандидатами — поиск дубля по тайтлу
        // смотрит в живой снапшот досок. Только Live.
        if plan.mode == Mode::Live {
            self.master_ci_pass(&boards, now_ms, &mut out).await;
        }
        let rows = collect_candidates(&mut boards, only);
        // Граница возвратов мёртвого хода (#2793): записи строк, ушедших
        // из контура, чистятся на полном зрении досок (прецедент
        // prune_questions выше) — карта процесса не растёт безгранично.
        if out.boards_failed.is_empty() {
            let live: std::collections::HashSet<(String, u64)> = rows
                .iter()
                .map(|(_, _, b, t)| (b.board.clone(), t.number()))
                .collect();
            self.turn_returns
                .lock()
                .unwrap()
                .retain(|k, _| live.contains(&(k.0.clone(), k.1)));
        }
        let holders = self.stage_holders(&rows);
        // Вопросы агентов (#2007): проход до обхода строк — слот из общего
        // active_now, правило порядка по карте держателей стадий. Исключение
        // из «проход ячейки не читает»: снапшот служит только порядку,
        // резолв адресата вопроса остался в task_ask.
        self.question_pass(plan, &holders, &mut active_now, &mut out)
            .await;
        for (_, _, board, task) in &rows {
            // Пер-проектное зрение (#1263): контекст доски — список её
            // исполнителя; чужие исполнители зрение проекта не гасят.
            let executor = self.sessions.project_executor_name(&board.project);
            let sightings = scan
                .sight_by_executor
                .get(executor.as_str())
                .and_then(|v| v.as_deref());
            let ctx = RowContext {
                sightings,
                enrich_failed: &enrich_failed,
                preempts: &preempt_pool,
            };
            let view = RowView {
                plan,
                board,
                task_ref: task,
                now,
                now_ms,
                ctx: &ctx,
            };
            let mut effects = row::RowEffects {
                active_now: &mut active_now,
                out: &mut out,
            };
            self.process_row(&view, &mut effects).await?;
        }
        self.run_finish(&out, plan);
        Ok(out)
    }
}
