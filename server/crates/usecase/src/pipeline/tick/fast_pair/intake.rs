//! Приём строк и жизнь батча (правила 2 и 6 плана): fast-строка в In
//! Progress без claim входит в открытый батч или открывает новый; закрытие —
//! PR смёржен и строк в работе нет. Подготовка env и размещение девелопера.

use super::PairCtx;
use crate::error::{UsecaseError, UsecaseResult};
use crate::pipeline::tick::TickUseCase;
use crate::ports::PrState;
use crate::ports_fast_pair::FastBatch;
use uwuwu_domain::Status;

impl TickUseCase {
    /// Приём: батч пересобирается по живым строкам — терминальные и ушедшие
    /// с доски номера снимаются, новые In Progress и Result review без claim
    /// добавляются; строка в Review без батча (батч закрылся до выката или
    /// по парковке финиша) входит в батч и получает финиш-промпт.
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
        let mut fresh: Vec<u64> = ctx
            .rows
            .iter()
            .filter(|t| {
                matches!(
                    t.status(),
                    Status::InProgress | Status::ReviewResult | Status::UserReview
                ) && !numbers.contains(&t.number())
            })
            .map(|t| t.number())
            .collect();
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
                // входит: это ожидание финиша девелопером (мерж + Done).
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
            // дело — финиш (мерж + Done), а не новая работа на ветке батча.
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

    /// Строки батча в Review — ждут финиша девелопера (мерж + Done), в том
    /// числе строки со своей веткой (uwuwu#3398).
    pub(super) fn approved_rows(ctx: &PairCtx<'_>, b: &FastBatch) -> Vec<u64> {
        super::life::rows_in(ctx.rows, &b.tasks, Status::UserReview)
    }

    /// Закрытие батча (правило 6): строк в работе нет, PR смёржен, строк,
    /// ждущих Done от девелопера пары, нет (uwuwu#3398). Проба идёт через
    /// кэш PR по URL.
    pub(super) async fn pair_batch_closed(
        &self,
        ctx: &PairCtx<'_>,
        b: &FastBatch,
    ) -> UsecaseResult<bool> {
        if !b.merge_ready {
            return Ok(false);
        }
        // Approved строки в Review ждут, пока девелопер пары смержит PR и
        // поставит Done: батч не закрывается, иначе финиш-промпт некому везти.
        if !Self::approved_rows(ctx, b).is_empty() {
            return Ok(false);
        }
        // PR ещё нет (девелопер не открыл или ячейка не видна) — закрывать нечего.
        // PR ветки батча: строки со своей веткой (чужой PR, в том числе уже
        // смёрженный после возврата из Needs attention) в пробу не попадают.
        let branch_rows = Self::batch_branch_rows(ctx, b);
        let Some(pr) = ctx
            .rows
            .iter()
            .filter(|t| branch_rows.contains(&t.number()))
            .find_map(|t| t.pr())
        else {
            return Ok(false);
        };
        match self.prs.probe(&ctx.bp.repo, Some(pr.as_str()), None).await {
            Ok(probe) if probe.state == PrState::Merged => Ok(true),
            Ok(_) => Ok(false),
            Err(e) => {
                tracing::info!(
                    event = "fast_pair.close_probe_failed",
                    project = %ctx.bp.project,
                    anchor = b.anchor,
                    error = %e,
                    "Проба PR батча отказала — закрытие следующим тиком"
                );
                Ok(false)
            }
        }
    }
}
