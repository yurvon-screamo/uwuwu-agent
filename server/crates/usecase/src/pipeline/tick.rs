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
pub(crate) mod fast_pair;

use fast_pair::FastPairPolicy;
pub(crate) mod master_ci;
mod observe;
mod preempt;
mod preempt_continue;
mod review;
mod row;
mod run;
mod run_log;
mod run_main;
mod run_pool;
mod spawn;
mod spawn_apply;
mod state;
mod tester_gate;
mod types;

pub(crate) use row::{RowContext, RowEffects, RowView, SpawnAttempt};
pub(crate) use state::{
    collect_candidates, prune_turn_returns, question_live_rows, CupGate, PreemptCandidate,
    PreemptPool, SpawnHold,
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
    /// Watcher красного master (uwuwu#2492): None — проход инертен.
    pub master_ci: Option<Arc<dyn MasterCiProbe>>,
    pub writer: Option<Arc<dyn TaskWriter>>,
    /// Мастер-пара fast-строк (uwuwu#3258, секция `[fast_pair]`); None — off.
    pub fast_pair_policy: Option<FastPairPolicy>,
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
