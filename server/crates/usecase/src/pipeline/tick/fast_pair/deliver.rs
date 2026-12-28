//! Одна доставка на пару за тик (правила 3, 4 и 7 плана): работа девелопера
//! раньше ревью; промпт идёт в idle-сессию за гейтами; затихание — три
//! «пустых» хода подряд после доставленного промпта — паркует рабочие строки.

use super::life::{rows_in, snapshot};
use super::{prompt, PairCtx, DEV_ROLE, IDLE_ROUNDS_CAP, REVIEW_ROLE};
use crate::error::UsecaseResult;
use crate::pipeline::tick::TickUseCase;
use crate::ports_fast_pair::FastBatch;
use crate::router::Gateway;
use uwuwu_domain::Status;

impl TickUseCase {
    pub(super) async fn pair_deliver(
        &self,
        ctx: &mut PairCtx<'_>,
        gateway: &Gateway,
        b: &mut FastBatch,
    ) -> UsecaseResult<()> {
        let work = rows_in(ctx.rows, &b.tasks, Status::InProgress);
        if !work.is_empty() {
            return self.pair_dev_turn(ctx, gateway, b, &work).await;
        }
        let review = rows_in(ctx.rows, &b.tasks, Status::ReviewResult);
        if !review.is_empty() {
            return self.pair_review_turn(ctx, gateway, b, &review).await;
        }
        Ok(())
    }

    /// Правило 3: есть строки In Progress, девелопер idle → промпт батча.
    /// Компакт по порогу токенов (UC-5) — промпт следующим тиком.
    async fn pair_dev_turn(
        &self,
        ctx: &mut PairCtx<'_>,
        gateway: &Gateway,
        b: &mut FastBatch,
        work: &[u64],
    ) -> UsecaseResult<()> {
        let (session, fresh) = self.pair_session(ctx, gateway, DEV_ROLE).await?;
        if !self.pair_env_ready(ctx, gateway, b).await? {
            return Ok(());
        }
        self.pair_place_dev(ctx, gateway, &session, b.anchor).await;
        if self.pair_turn_blocked(ctx, gateway, &session, fresh).await {
            return Ok(());
        }
        if let Some(first) = ctx.rows.iter().find(|t| t.number() == work[0]) {
            if self.pair_gate_held(ctx, first, DEV_ROLE) {
                return Ok(());
            }
        }
        let snap = snapshot(ctx.rows, &b.tasks);
        if snap == b.dev_snapshot && b.dev_idle_rounds + 1 >= IDLE_ROUNDS_CAP {
            self.pair_park(
                ctx,
                b,
                work,
                "девелопер три тика подряд отвечал без смены статусов строк батча",
            )
            .await;
            b.dev_snapshot = snapshot(ctx.rows, &b.tasks);
            b.dev_idle_rounds = 0;
            return Ok(());
        }
        if self.pair_dev_compact(ctx, gateway, &session).await {
            return Ok(());
        }
        let prompt = prompt::dev_prompt(ctx, b, work);
        match gateway.prompt(&session, &prompt).await {
            Ok(()) => {
                *ctx.active_now += 1;
                b.dev_idle_rounds = if snap == b.dev_snapshot {
                    b.dev_idle_rounds + 1
                } else {
                    0
                };
                b.dev_snapshot = snap;
                tracing::info!(
                    event = "fast_pair.dev_prompt_delivered",
                    project = %ctx.bp.project,
                    anchor = b.anchor,
                    rows = work.len(),
                    session = %session,
                    idle_rounds = b.dev_idle_rounds,
                    "Промпт батча доставлен девелоперу пары"
                );
            }
            Err(e) => {
                ctx.out.actions_failed += 1;
                tracing::warn!(
                    event = "fast_pair.dev_prompt_failed",
                    project = %ctx.bp.project,
                    session = %session,
                    error = %e,
                    "Промпт девелоперу пары не доставлен — ретрай следующим тиком"
                );
            }
        }
        Ok(())
    }

    /// Правило 4: есть строки в Result review, ревьювер idle → компакт, затем
    /// промпт ревью батча. Счёт раундов правок: кап — парковка (как цикл-
    /// гард построчного контура).
    async fn pair_review_turn(
        &self,
        ctx: &mut PairCtx<'_>,
        gateway: &Gateway,
        b: &mut FastBatch,
        review: &[u64],
    ) -> UsecaseResult<()> {
        let (session, fresh) = self.pair_session(ctx, gateway, REVIEW_ROLE).await?;
        if self.pair_turn_blocked(ctx, gateway, &session, fresh).await {
            return Ok(());
        }
        let snap = snapshot(ctx.rows, &b.tasks);
        let regressed: Vec<u64> = snap
            .iter()
            .filter(|(n, s)| {
                super::life::snap_status(&b.review_snapshot, *n)
                    == Some(crate::naming::status_name(Status::ReviewResult))
                    && *s == crate::naming::status_name(Status::InProgress)
            })
            .map(|(n, _)| *n)
            .collect();
        let cap = crate::runtime_values::review_round_cap();
        if !regressed.is_empty() {
            b.review_rounds += 1;
            if b.review_rounds >= cap {
                self.pair_park(
                    ctx,
                    b,
                    &regressed,
                    "ревьювер семь раундов подряд возвращал правки",
                )
                .await;
                b.review_rounds = 0;
                b.review_snapshot = snap;
                return Ok(());
            }
        } else if b.review_snapshot != snap {
            b.review_rounds = 0;
        }
        if let Some(first) = ctx.rows.iter().find(|t| t.number() == review[0]) {
            if self.pair_gate_held(ctx, first, REVIEW_ROLE) {
                return Ok(());
            }
        }
        if snap == b.review_snapshot && b.review_idle_rounds + 1 >= IDLE_ROUNDS_CAP {
            self.pair_park(
                ctx,
                b,
                review,
                "ревьювер три тика подряд отвечал без вердикта по строкам батча",
            )
            .await;
            b.review_snapshot = snap;
            b.review_idle_rounds = 0;
            return Ok(());
        }
        if let Err(e) = gateway.compact_session(&session).await {
            ctx.out.actions_failed += 1;
            tracing::warn!(event = "fast_pair.review_compact_failed", session = %session, error = %e, "Компакт ревьювера не принят — промпт следующим тиком");
            return Ok(());
        }
        let prompt = prompt::review_prompt(ctx, b, review);
        match gateway.prompt(&session, &prompt).await {
            Ok(()) => {
                *ctx.active_now += 1;
                b.review_idle_rounds = if snap == b.review_snapshot {
                    b.review_idle_rounds + 1
                } else {
                    0
                };
                b.review_snapshot = snap;
                tracing::info!(
                    event = "fast_pair.review_prompt_delivered",
                    project = %ctx.bp.project,
                    anchor = b.anchor,
                    rows = review.len(),
                    session = %session,
                    "Промпт ревью батча доставлен (компакт admitted перед циклом)"
                );
            }
            Err(e) => {
                ctx.out.actions_failed += 1;
                tracing::warn!(event = "fast_pair.review_prompt_failed", session = %session, error = %e, "Промпт ревьюверу не доставлен — ретрай следующим тиком");
            }
        }
        Ok(())
    }
}
