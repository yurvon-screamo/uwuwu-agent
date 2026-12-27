//! Мастер-пара fast-задач (uwuwu#3258): по одной долгоживущей паре
//! «девелопер + ревьювер» на проект; fast-строки включённой доски идут в
//! один батч — одна ветка, один PR, мерж демоном. Нестрочный проход тика
//! (рядом с `master_ci_pass` и `question_pass`): приём → жизнь привязок →
//! одна доставка на пару за тик. Состояние батча — `FastBatch` в state.json,
//! привязки сессий — общая карта мастер-привязок «роль:проект».

mod deliver;
mod env;
mod hung;
mod intake;
mod life;
mod park;
mod prompt;

pub use prompt::{FAST_PAIR_DEV_MARKER, FAST_PAIR_REVIEW_MARKER};

use super::run::RunScan;
use super::{BoardPlan, Mode, Task, TickOutcome, TickPlan, TickUseCase};
use crate::error::UsecaseResult;
use crate::ports::SessionInfo;
use std::collections::HashSet;

/// Пороги пары из секции `[fast_pair]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FastPairPolicy {
    /// Автокомпакт девелопера: абсолютные токены контекста (UC-5, 500k).
    pub dev_compact_tokens: u64,
    /// Кулдаун между адмиссиями компакта (метка до POST).
    pub compact_cooldown_ms: u64,
}

/// Роли привязок пары — те же имена, что у агентов стадий: авторство
/// комментариев сессии пары резолвится в канал dev (`channel_of_actor_kind`).
/// Роли привязок пары — стоп-лист `task_claim` (строки пары живут без ячеек).
pub const FAST_PAIR_ROLES: [&str; 2] = ["developer", "code-quality-reviewer"];

pub(crate) const DEV_ROLE: &str = "developer";
pub(crate) const REVIEW_ROLE: &str = "code-quality-reviewer";

/// Порог затихания (правило 7): подряд «пустые» ходы после доставленного промпта.
pub(crate) const IDLE_ROUNDS_CAP: u32 = 3;

/// Срез прохода по одному проекту: доска-носитель, строки пары, снапшот
/// сессий исполнителя, политика и счётчики тика.
pub(crate) struct PairCtx<'a> {
    pub(super) plan: &'a TickPlan,
    pub(super) bp: &'a BoardPlan,
    pub(super) rows: &'a [Task],
    /// Строки с отказом enrichment: не видны в `rows`, из батча не снимаются.
    pub(super) enrich_failed: &'a HashSet<u64>,
    pub(super) scan: &'a [SessionInfo],
    pub(super) policy: &'a FastPairPolicy,
    pub(super) now_ms: u64,
    pub(super) active_now: &'a mut usize,
    pub(super) out: &'a mut TickOutcome,
}

impl TickUseCase {
    /// Ведёт ли пара эту строку (правило 2 плана): доска включена, fast-
    /// строка, ячейки слотов пусты. Строка с живым claim доигрывается
    /// построчным контуром целиком.
    pub(crate) fn in_pair_scope(&self, bp: &BoardPlan, task: &Task) -> bool {
        bp.fast_pair && uwuwu_domain::is_fast_row(task) && !uwuwu_domain::has_stage_session(task)
    }

    /// Плечо automerge строк батча открывается, когда в батче нет строк в
    /// работе (In Progress, Result review); Needs attention мерж не держит.
    pub(crate) fn pair_merge_allowed(&self, bp: &BoardPlan) -> bool {
        self.state
            .fast_pair_batch(&bp.project)
            .is_none_or(|b| b.merge_ready)
    }

    /// Нестрочный проход: только Live, по одному проекту за итерацию
    /// (доски одного проекта делят пару — ключ состояния «проект»).
    pub(crate) async fn pair_pass(
        &self,
        plan: &TickPlan,
        boards: &[(&BoardPlan, Vec<Task>)],
        scan: &RunScan,
        enrich_failed: &HashSet<u64>,
        active_now: &mut usize,
        out: &mut TickOutcome,
    ) {
        let Some(policy) = self.fast_pair_policy.as_ref() else {
            return;
        };
        if plan.mode != Mode::Live {
            return;
        }
        let mut seen: HashSet<String> = HashSet::new();
        let now_ms = self.clock.now_ms();
        for (bp, tasks) in boards {
            if !bp.fast_pair || !seen.insert(bp.project.clone()) {
                continue;
            }
            // Строки enrichment-отказа не видны по ячейкам — приём отложен.
            let rows: Vec<Task> = tasks
                .iter()
                .filter(|t| {
                    uwuwu_domain::is_fast_row(t)
                        && !uwuwu_domain::has_stage_session(t)
                        && !enrich_failed.contains(&t.number())
                })
                .cloned()
                .collect();
            let mut ctx = PairCtx {
                plan,
                bp,
                rows: &rows,
                enrich_failed,
                scan: &scan.scan,
                policy,
                now_ms,
                active_now,
                out,
            };
            if let Err(e) = self.pair_project(&mut ctx).await {
                tracing::warn!(
                    event = "fast_pair.pass_failed",
                    project = %bp.project,
                    error = %e,
                    "Проход мастер-пары отказал — повтор следующим тиком"
                );
                ctx.out.actions_failed += 1;
            }
        }
    }

    /// Один проект: приём → закрытие → жизнь привязок → одна доставка.
    async fn pair_project(&self, ctx: &mut PairCtx<'_>) -> UsecaseResult<()> {
        let project = &ctx.bp.project;
        let mut batch = self.state.fast_pair_batch(project);
        self.pair_intake(ctx, &mut batch).await?;
        if let Some(b) = batch.as_ref() {
            if b.tasks.is_empty() || self.pair_batch_closed(ctx, b).await? {
                tracing::info!(
                    event = "fast_pair.batch_closed",
                    project = %project,
                    anchor = b.anchor,
                    rows = b.tasks.len(),
                    "Батч мастер-пары закрыт"
                );
                batch = None;
            }
        }
        self.state.set_fast_pair_batch(project, batch.clone());
        let gateway = self.sessions.project(project);
        for role in [DEV_ROLE, REVIEW_ROLE] {
            if let Life::Defer = self.pair_life(ctx, &gateway, role).await {
                return Ok(());
            }
        }
        let Some(mut b) = batch else {
            return Ok(());
        };
        self.pair_deliver(ctx, &gateway, &mut b).await?;
        self.state.set_fast_pair_batch(project, Some(b));
        Ok(())
    }
}

/// Исход life-проверки привязки роли.
pub(super) enum Life {
    /// Привязка жива (сессия) или её нет — создать при необходимости.
    Ready,
    /// Состояние неизвестно: проход по проекту отложен (UC-9: сессию не трогаем).
    Defer,
}
