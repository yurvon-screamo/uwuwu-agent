//! Приём строк и жизнь батча (правила 2 и 6 плана): fast-строка в In
//! Progress без claim входит в открытый батч или открывает новый; закрытие —
//! PR смёржен и строк в работе нет. Подготовка env и размещение девелопера.

use super::PairCtx;
use crate::error::{UsecaseError, UsecaseResult};
use crate::pipeline::tick::TickUseCase;
use crate::ports::PrState;
use crate::ports_fast_pair::FastBatch;
use uwuwu_domain::{Status, Task};

impl TickUseCase {
    /// Приём: батч пересобирается по живым строкам — терминальные и ушедшие
    /// с доски номера снимаются, новые In Progress и Result review без claim
    /// добавляются; строка в Review без батча (батч закрылся до выката или
    /// по парковке финиша) входит в батч и получает финиш-промпт — кроме
    /// строк, уже оставленных владельцу на финише (#3459): automerge off
    /// или смёрженный PR означают «долежала в Review у владельца», в батч
    /// такую не принимаем, иначе финиш-промпт ходил бы по кругу.
    pub(super) async fn pair_intake(
        &self,
        ctx: &PairCtx<'_>,
        batch: &mut Option<FastBatch>,
    ) -> UsecaseResult<()> {
        let mut numbers: Vec<u64> = batch.as_ref().map(|b| b.tasks.clone()).unwrap_or_default();
        // строка с отказом enrichment не видна в снапшоте — остаётся в батче
        numbers.retain(|n| {
            ctx.enrich_failed.contains(n)
                || ctx
                    .rows
                    .iter()
                    .any(|t| t.number() == *n && !t.status().is_terminal())
        });
        let mut opened: Option<u64> = None;
        let mut fresh: Vec<u64> = Vec::new();
        for t in ctx.rows.iter().filter(|t| {
            matches!(
                t.status(),
                Status::InProgress | Status::ReviewResult | Status::UserReview
            ) && !numbers.contains(&t.number())
        }) {
            if t.status() == Status::UserReview && self.pair_row_left_for_owner(ctx, t).await {
                tracing::debug!(
                    event = "fast_pair.row_left_for_owner",
                    project = %ctx.bp.project,
                    number = t.number(),
                    "Строка в Review уже финиширована парой — осталась владельцу (#3459)"
                );
                continue;
            }
            fresh.push(t.number());
        }
        fresh.sort_unstable();
        for n in fresh {
            if batch.is_none() {
                opened = Some(n);
                *batch = Some(FastBatch {
                    anchor: n,
                    opened_ms: ctx.now_ms,
                    ..FastBatch::default()
                });
            }
            numbers.push(n);
        }
        numbers.sort_unstable();
        match batch.as_mut() {
            Some(b) => {
                let added = b.tasks != numbers;
                b.tasks = numbers;
                // «В работе» — In Progress и Result review; Review здесь не
                // входит: это ожидание финиша девелопером (мерж; строка
                // остаётся в Review владельца, #3459).
                b.merge_ready = !ctx.rows.iter().any(|t| {
                    b.tasks.contains(&t.number())
                        && matches!(t.status(), Status::InProgress | Status::ReviewResult)
                });
                if let Some(anchor) = opened {
                    tracing::info!(
                        event = "fast_pair.batch_opened",
                        project = %ctx.bp.project,
                        anchor,
                        "Открыт батч мастер-пары"
                    );
                }
                if added || opened.is_some() {
                    let anchor = b.anchor;
                    self.pair_set_branches(ctx, &b.tasks, anchor).await?;
                }
            }
            None => return Ok(()),
        }
        Ok(())
    }

    /// Ячейка Branch строк батча — ветка батча `work/task-<anchor>`. Строка,
    /// принятая в Result review со своей веткой (построчный девелопер успел
    /// отработать до включения доски), ветку и PR не меняет: её код лежит
    /// там, ревьювер получает её отдельной группой. Строка, вернувшаяся из
    /// Needs attention после мержа, ветку получает заново на приёме.
    async fn pair_set_branches(
        &self,
        ctx: &PairCtx<'_>,
        tasks: &[u64],
        anchor: u64,
    ) -> UsecaseResult<()> {
        let branch =
            uwuwu_domain::BranchName::parse(&format!("work/task-{anchor}")).ok_or_else(|| {
                UsecaseError::Board(format!("branch work/task-{anchor} fails BranchName::parse"))
            })?;
        for n in tasks {
            let Some(t) = ctx.rows.iter().find(|t| t.number() == *n) else {
                continue;
            };
            // Строка в Review ветку не получает: за ней стоит approve, её
            // дело — финиш (мерж; строка остаётся в Review владельца),
            // а не новая работа на ветке батча.
            if t.status() == Status::UserReview {
                continue;
            }
            let own = t.status() == Status::ReviewResult && t.branch().is_some();
            let same = t.branch().is_some_and(|b| b.as_str() == branch.as_str());
            if !own && !same {
                self.board.set_branch(&ctx.bp.board, *n, &branch).await?;
            }
        }
        Ok(())
    }

    /// Строки батча на ветке батча (свои Branch/PR несут только они).
    pub(super) fn batch_branch_rows(ctx: &PairCtx<'_>, b: &FastBatch) -> Vec<u64> {
        let branch = format!("work/task-{}", b.anchor);
        b.tasks
            .iter()
            .copied()
            .filter(|n| {
                ctx.rows
                    .iter()
                    .any(|t| t.number() == *n && t.branch().is_none_or(|x| x.as_str() == branch))
            })
            .collect()
    }

    /// Строки батча в Review — ждут финиша девелопера (мерж; строка
    /// остаётся в Review владельца), в том числе строки со своей веткой
    /// (uwuwu#3398, #3459).
    pub(super) fn approved_rows(ctx: &PairCtx<'_>, b: &FastBatch) -> Vec<u64> {
        super::life::rows_in(ctx.rows, &b.tasks, Status::UserReview)
    }

    /// Оставлена ли строка владельцу на финише пары (#3459): девелопер
    /// после мержа ставит строке automerge off и оставляет её в Review;
    /// смёрженный PR — тот же исход при внешнем мерже. Проба отказала —
    /// строка не считается оставленной (финиш переедет повторно).
    async fn pair_row_left_for_owner(&self, ctx: &PairCtx<'_>, t: &Task) -> bool {
        if !t.automerge() {
            return true;
        }
        let Some(pr) = t.pr() else {
            return false;
        };
        matches!(
            self.prs.probe(&ctx.bp.repo, Some(pr.as_str()), None).await,
            Ok(probe) if probe.state == PrState::Merged
        )
    }

    /// Завершён ли финишный ход по снимку (#3459): после финиш-промпта
    /// снимок статусов не изменился, девелопер сделал ещё один пустой ход
    /// (dev_idle_rounds ≥ 1) и каждая строка батча помечена automerge off —
    /// девелопер смержил и оставил строки в Review владельца.
    fn pair_finish_completed(ctx: &PairCtx<'_>, b: &FastBatch) -> bool {
        if b.dev_idle_rounds == 0 || Self::approved_rows(ctx, b).is_empty() {
            return false;
        }
        if b.dev_snapshot != super::life::snapshot(ctx.rows, &b.tasks) {
            return false;
        }
        b.tasks.iter().all(|n| {
            ctx.rows
                .iter()
                .find(|t| t.number() == *n)
                .is_some_and(|t| !t.automerge())
        })
    }

    /// Закрытие батча (правило 6): строк в работе нет и PR смёржен, либо
    /// финишный ход завершён девелопером (#3459: строки остаются в Review
    /// владельца, Done не ставится). Проба идёт через кэш PR по URL.
    pub(super) async fn pair_batch_closed(
        &self,
        ctx: &PairCtx<'_>,
        b: &FastBatch,
    ) -> UsecaseResult<bool> {
        if !b.merge_ready {
            return Ok(false);
        }
        // PR ветки батча: строки со своей веткой (чужой PR, в том числе уже
        // смёрженный после возврата из Needs attention) в пробу не попадают.
        // PR ещё нет (девелопер не открыл или ячейка не видна) — по пробе
        // закрывать нечего, решает снимок финиша ниже.
        let branch_rows = Self::batch_branch_rows(ctx, b);
        let pr = ctx
            .rows
            .iter()
            .filter(|t| branch_rows.contains(&t.number()))
            .find_map(|t| t.pr());
        if let Some(pr) = pr {
            match self.prs.probe(&ctx.bp.repo, Some(pr.as_str()), None).await {
                Ok(probe) if probe.state == PrState::Merged => return Ok(true),
                Ok(_) => {}
                Err(e) => {
                    tracing::info!(
                        event = "fast_pair.close_probe_failed",
                        project = %ctx.bp.project,
                        anchor = b.anchor,
                        error = %e,
                        "Проба PR батча отказала — закрытие следующим тиком"
                    );
                }
            }
        }
        // #3459: PR не смёржен по пробе (или пробы нет), но финишный ход
        // девелопера завершён — строки помечены automerge off и остаются
        // в Review владельца; батч закрывается, строки не трогаем.
        Ok(Self::pair_finish_completed(ctx, b))
    }
}
