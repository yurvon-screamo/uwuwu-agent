//! Env батча мастер-пары: `task-env <anchor>` один раз на открытие. Сессия
//! девелопера живёт в стабильном каталоге проекта и в env не переезжает (uwuwu#3425).

use super::{PairCtx, DEV_ROLE};
use crate::error::UsecaseResult;
use crate::pipeline::tick::TickUseCase;
use crate::ports::SessionSpec;
use crate::ports_fast_pair::FastBatch;
use crate::router::Gateway;
use uwuwu_domain::AgentSlot;

impl TickUseCase {
    /// Env батча готовится один раз на открытие (bootstrap task-env, без
    /// LLM); сбой — ретрай следующим тиком, промпт девелопера не едет.
    pub(super) async fn pair_env_ready(
        &self,
        ctx: &PairCtx<'_>,
        gateway: &Gateway,
        b: &mut FastBatch,
    ) -> UsecaseResult<bool> {
        if b.env_ready {
            return Ok(true);
        }
        let boot_model = self.models.for_default();
        let boot = gateway
            .create_session(&SessionSpec {
                directory: ctx.bp.checkout.clone(),
                title: format!("bootstrap мастер-пара {}", b.anchor),
                custom_agent: None,
                agent: AgentSlot::Default,
                model: boot_model.model,
                variant: boot_model.variant,
                bootstrap: true,
            })
            .await?;
        let run = gateway
            .run_command(
                &boot,
                "task-env",
                &b.anchor.to_string(),
                crate::runtime_values::task_env_command_budget_ms(),
            )
            .await;
        let _ = gateway.delete_session(&boot).await;
        match run {
            Ok(()) => {
                b.env_ready = true;
                Ok(true)
            }
            Err(e) => {
                tracing::warn!(
                    event = "fast_pair.env_failed",
                    project = %ctx.bp.project,
                    anchor = b.anchor,
                    error = %e,
                    "task-env батча не выполнен — повтор следующим тиком"
                );
                Ok(false)
            }
        }
    }

    /// Девелопер зафиксирован в стабильном каталоге проекта (uwuwu#3425):
    /// сессия не переезжает в env батча, промпт называет каталог env
    /// абсолютным путём. Сессия, оставшаяся в env прошлого батча (до фикса
    /// пара переносила её), один раз возвращается в стабильный каталог;
    /// отказ переноса — повтор следующим тиком, работа не блокируется.
    pub(super) async fn pair_pin_dev(&self, ctx: &PairCtx<'_>, gateway: &Gateway, session: &str) {
        let Some((bound, model, dir)) = self.state.master_binding(DEV_ROLE, &ctx.bp.project) else {
            return;
        };
        if bound != session || dir == ctx.bp.checkout {
            return;
        }
        match gateway.move_session(session, &ctx.bp.checkout).await {
            Ok(()) => {
                self.state.set_master_binding(
                    DEV_ROLE,
                    &ctx.bp.project,
                    session,
                    &model,
                    &ctx.bp.checkout,
                );
                if let Err(e) = self.state.save() {
                    tracing::warn!(
                        event = "fast_pair.state_save_failed",
                        project = %ctx.bp.project,
                        error = %e,
                        "Каталог привязки девелопера не персистится"
                    );
                }
            }
            Err(e) => tracing::info!(
                event = "fast_pair.move_unsupported",
                project = %ctx.bp.project,
                session,
                from = %dir,
                error = %e,
                "Возврат сессии в стабильный каталог не удался — повтор следующим тиком"
            ),
        }
    }
}
