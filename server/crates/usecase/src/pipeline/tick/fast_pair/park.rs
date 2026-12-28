//! Затихание пары (правило 7): парковка рабочих строк в Needs attention,
//! удержание занятой сессии, автокомпакт девелопера по порогу токенов (UC-5).

use super::{PairCtx, DEV_ROLE};
use crate::pipeline::tick::TickUseCase;
use crate::ports_fast_pair::FastBatch;
use crate::router::Gateway;
use uwuwu_domain::Status;

impl TickUseCase {
    /// Hung → abort (ход снят, промпт следующим тиком); занятая сессия
    /// (ход, компакция, usage-лимит) → промпт не идёт, счётчики стоят.
    pub(super) async fn pair_turn_blocked(
        &self,
        ctx: &PairCtx<'_>,
        gateway: &Gateway,
        session: &str,
        fresh: bool,
    ) -> bool {
        if self.pair_hung(ctx, gateway, session).await {
            return true;
        }
        if self.pair_held(ctx, gateway, session).await {
            return true;
        }
        // свежесозданная сессия ещё без ответа — уже idle
        !fresh && !self.session_idle(ctx.bp, session).await
    }

    /// Автокомпакт девелопера (UC-5): токены контекста ≥ порога и кулдаун
    /// прошёл → нативный compact (метка до POST). true — компакт отправлен,
    /// промпт ждёт следующего тика.
    pub(super) async fn pair_dev_compact(
        &self,
        ctx: &PairCtx<'_>,
        gateway: &Gateway,
        session: &str,
    ) -> bool {
        let Ok(Some(tokens)) = gateway.context_tokens(session).await else {
            return false;
        };
        let project = &ctx.bp.project;
        let last = self.state.master_compact_ms(DEV_ROLE, project);
        if tokens < ctx.policy.dev_compact_tokens
            || ctx.now_ms.saturating_sub(last) < ctx.policy.compact_cooldown_ms
        {
            return false;
        }
        self.state
            .set_master_compact_ms(DEV_ROLE, project, ctx.now_ms);
        if let Err(e) = self.state.save() {
            tracing::warn!(event = "fast_pair.state_save_failed", project, error = %e, "Метка компакта не персистится");
        }
        match gateway.compact_session(session).await {
            Ok(()) => {
                tracing::info!(
                    event = "fast_pair.dev_compacted",
                    project,
                    session,
                    tokens,
                    "Автокомпакт девелопера пары admitted"
                );
                true
            }
            Err(e) => {
                tracing::warn!(event = "fast_pair.dev_compact_failed", project, session, error = %e, "Адмиссия компакта не удалась — ретрай по кулдауну");
                false
            }
        }
    }

    /// Затихание: рабочие строки в Needs attention, один комментарий
    /// владельцу на anchor-строку; остальные строки батча едут дальше (UC-8).
    pub(super) async fn pair_park(
        &self,
        ctx: &mut PairCtx<'_>,
        b: &FastBatch,
        rows: &[u64],
        reason: &str,
    ) {
        for n in rows {
            match self
                .board
                .set_status(&ctx.bp.board, *n, Status::NeedsAttention)
                .await
            {
                Ok(_) => ctx.out.attention_flagged += 1,
                Err(e) => {
                    ctx.out.actions_failed += 1;
                    tracing::warn!(event = "fast_pair.park_failed", number = *n, error = %e, "Needs attention не записан — ретрай следующим тиком");
                }
            }
        }
        let list = rows
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(", #");
        let body = format!(
            "мастер-пара: {reason}. В Needs attention переведены: #{list}. \
             Ответ владельца (Needs attention → In Progress) возвращает строки в батч #{}; \
             до мержа — в тот же батч, после мержа — новым батчем от смёржнутой базы.",
            b.anchor
        );
        if let Err(e) = self.board.post_comment(b.anchor, &body).await {
            ctx.out.actions_failed += 1;
            tracing::warn!(event = "fast_pair.park_comment_failed", number = b.anchor, error = %e, "Комментарий затихания не опубликован");
        }
        tracing::warn!(
            event = "fast_pair.parked",
            project = %ctx.bp.project,
            anchor = b.anchor,
            rows = rows.len(),
            "Строки батча запаркованы по затиханию пары"
        );
    }
}
