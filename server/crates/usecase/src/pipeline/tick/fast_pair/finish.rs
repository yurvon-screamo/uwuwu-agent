//! Финиш батча (uwuwu#3398): после approve ревьювера строки в Review
//! возвращаются девелоперу пары — он мержит PR батча сам и оставляет
//! строки в Review владельца (automerge off — маркер финиша, #3459);
//! демон automerge строки пары не трогает. Здесь же общий хвост хода
//! девелопера (работа и финиш): затихание, автокомпакт, промпт.

/// Параметры хода девелопера: строки промпта, причина парковки по
/// затиханию, имя события доставки, текст промпта.
pub(super) struct DevSend<'a> {
    pub(super) rows: &'a [u64],
    pub(super) idle_reason: &'a str,
    pub(super) event: &'static str,
    pub(super) fail_event: &'static str,
    pub(super) prompt: String,
}

use super::life::snapshot;
use super::{prompt, PairCtx, DEV_ROLE, IDLE_ROUNDS_CAP};
use crate::error::UsecaseResult;
use crate::pipeline::tick::TickUseCase;
use crate::ports_fast_pair::FastBatch;
use crate::router::Gateway;

impl TickUseCase {
    /// Правила батча после approve: строки в Review, работы и ревью нет,
    /// девелопер idle → промпт финиша (мерж PR; строки — в Review владельцу).
    pub(super) async fn pair_finish_turn(
        &self,
        ctx: &mut PairCtx<'_>,
        gateway: &Gateway,
        b: &mut FastBatch,
        approved: &[u64],
    ) -> UsecaseResult<()> {
        let Some(session) = self.pair_dev_preamble(ctx, gateway, b, approved[0]).await? else {
            return Ok(());
        };
        self.pair_dev_send(
            ctx,
            gateway,
            b,
            &session,
            DevSend {
                rows: approved,
                idle_reason: "девелопер три тика подряд отвечал без смены статусов одобренных строк: PR батча не смержен или строки не оставлены в Review (automerge off)",
                event: "fast_pair.finish_prompt_delivered",
                fail_event: "fast_pair.finish_prompt_failed",
                prompt: prompt::finish_prompt(ctx, b, approved),
            },
        )
        .await
    }

    /// Общий хвост хода девелопера (работа и финиш): затихание по счётчику
    /// `dev_idle_rounds`, автокомпакт по порогу токенов (UC-5), промпт в
    /// idle-сессию. Снимок статусов — все строки батча (правило 7).
    pub(in crate::pipeline::tick::fast_pair) async fn pair_dev_send(
        &self,
        ctx: &mut PairCtx<'_>,
        gateway: &Gateway,
        b: &mut FastBatch,
        session: &str,
        send: DevSend<'_>,
    ) -> UsecaseResult<()> {
        let DevSend {
            rows,
            idle_reason,
            event,
            fail_event,
            prompt,
        } = send;
        let snap = snapshot(ctx.rows, &b.tasks);
        if snap == b.dev_snapshot && b.dev_idle_rounds + 1 >= IDLE_ROUNDS_CAP {
            self.pair_park(ctx, b, rows, idle_reason).await;
            b.dev_snapshot = snapshot(ctx.rows, &b.tasks);
            b.dev_idle_rounds = 0;
            return Ok(());
        }
        if self.pair_dev_compact(ctx, gateway, session).await {
            return Ok(());
        }
        match gateway.prompt(session, &prompt).await {
            Ok(()) => {
                *ctx.active_now += 1;
                b.dev_idle_rounds = if snap == b.dev_snapshot {
                    b.dev_idle_rounds + 1
                } else {
                    0
                };
                b.dev_snapshot = snap;
                tracing::info!(
                    event,
                    project = %ctx.bp.project,
                    anchor = b.anchor,
                    rows = rows.len(),
                    session,
                    idle_rounds = b.dev_idle_rounds,
                    "Промпт доставлен девелоперу пары"
                );
            }
            Err(e) => {
                ctx.out.actions_failed += 1;
                tracing::warn!(
                    event = fail_event,
                    project = %ctx.bp.project,
                    session,
                    error = %e,
                    "Промпт девелоперу пары не доставлен — ретрай следующим тиком"
                );
            }
        }
        Ok(())
    }
}

impl TickUseCase {
    /// Общая преамбула ходов девелопера — работа (`pair_dev_turn`) и финиш
    /// (`pair_finish_turn`): сессия, env, пин каталога, удержания хода и
    /// гейта. None — ход пропущен (правило удержания написано один раз,
    /// uwuwu#3422).
    pub(super) async fn pair_dev_preamble(
        &self,
        ctx: &PairCtx<'_>,
        gateway: &Gateway,
        b: &mut FastBatch,
        first_number: u64,
    ) -> UsecaseResult<Option<String>> {
        let (session, fresh) = self.pair_session(ctx, gateway, DEV_ROLE).await?;
        if !self.pair_env_ready(ctx, gateway, b).await? {
            return Ok(None);
        }
        self.pair_pin_dev(ctx, gateway, &session).await;
        if self.pair_turn_blocked(ctx, gateway, &session, fresh).await {
            return Ok(None);
        }
        if let Some(first) = ctx.rows.iter().find(|t| t.number() == first_number) {
            if self.pair_gate_held(ctx, first, DEV_ROLE) {
                return Ok(None);
            }
        }
        Ok(Some(session))
    }
}
