//! Env батча мастер-пары: `task-env <anchor>` один раз на открытие и
//! размещение девелопера в env (перенос сессии, fallback в мастер-чекаут).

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

    /// Размещение девелопера в env батча: живая проба `move_session`; при
    /// отказе или отказе MCP-префлайта в env — fallback (сессия остаётся в
    /// мастер-чекауте, промпт называет каталог env).
    pub(super) async fn pair_place_dev(
        &self,
        ctx: &PairCtx<'_>,
        gateway: &Gateway,
        session: &str,
        anchor: u64,
    ) {
        let env = ctx.bp.env_repo_dir(anchor);
        let project = &ctx.bp.project;
        let Some((_, model, checkout)) = self.state.master_binding(DEV_ROLE, project) else {
            return;
        };
        if checkout == env {
            return;
        }
        let placed = match gateway.move_session(session, &env).await {
            Ok(()) => match gateway.mcp_preflight(&env).await {
                Ok(()) => true,
                Err(e) => {
                    tracing::warn!(
                        event = "fast_pair.move_preflight_failed",
                        project,
                        session,
                        error = %e,
                        "MCP-префлайт в env батча отказал — сессия возвращена в чекаут"
                    );
                    let _ = gateway.move_session(session, &ctx.bp.checkout).await;
                    false
                }
            },
            Err(e) => {
                tracing::info!(
                    event = "fast_pair.move_unsupported",
                    project,
                    session,
                    error = %e,
                    "Перенос сессии недоступен — fallback: промпт называет каталог env"
                );
                false
            }
        };
        let dir = if placed {
            env.as_str()
        } else {
            ctx.bp.checkout.as_str()
        };
        self.state
            .set_master_binding(DEV_ROLE, project, session, &model, dir);
        if let Err(e) = self.state.save() {
            tracing::warn!(
                event = "fast_pair.state_save_failed",
                project,
                error = %e,
                "Каталог привязки девелопера не персистится"
            );
        }
    }
}
