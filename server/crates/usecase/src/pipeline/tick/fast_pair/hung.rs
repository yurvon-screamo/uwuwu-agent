//! Hung-контур пары (правило 8) и удержания доставки: занятая сессия,
//! идущая компакция, usage-лимит (#3025), гейты CUP и пика.

use super::life::slot_of;
use super::{PairCtx, DEV_ROLE};
use crate::pipeline::tick::TickUseCase;
use crate::router::Gateway;
use uwuwu_domain::{Action, Gate, Task};

impl TickUseCase {
    /// Hung-сессия пары (правило 8): busy без running-джобов, активности
    /// нет дольше горизонта мягкой тишины → abort без delete; промпт
    /// следующим тиком по правилам 3 и 4. true — ход прерван.
    pub(super) async fn pair_hung(
        &self,
        ctx: &PairCtx<'_>,
        gateway: &Gateway,
        session: &str,
    ) -> bool {
        if !ctx.scan.iter().any(|s| s.id == session && s.busy) {
            return false;
        }
        let Ok(Some(ms)) = gateway.last_activity_ms(session).await else {
            return false;
        };
        let idle_ms = ctx.now_ms.saturating_sub(ms);
        if idle_ms <= crate::runtime_values::stall_soft_silence_ms() {
            return false;
        }
        if !matches!(gateway.background_busy(session).await, Ok(None)) {
            return false;
        }
        match gateway.abort_session(session).await {
            Ok(()) => {
                tracing::warn!(
                    event = "fast_pair.hung_aborted",
                    project = %ctx.bp.project,
                    session,
                    idle_ms,
                    "Hung-сессия пары прервана (abort без delete)"
                );
                true
            }
            Err(e) => {
                tracing::warn!(
                    event = "fast_pair.hung_abort_failed",
                    session,
                    error = %e,
                    "Abort hung-сессии не доставлен — ретрай следующим тиком"
                );
                false
            }
        }
    }

    /// Занята ли сессия для промпта: ход в полёте, идущая компакция или
    /// usage-лимит (#3025) — промпт не идёт, счётчики затихания не растут.
    pub(super) async fn pair_held(
        &self,
        ctx: &PairCtx<'_>,
        gateway: &Gateway,
        session: &str,
    ) -> bool {
        if ctx.scan.iter().any(|s| s.id == session && s.busy) {
            return true;
        }
        if matches!(gateway.compaction_running_ms(session).await, Ok(Some(_))) {
            return true;
        }
        matches!(
            gateway.last_turn_probe(session).await,
            Ok(Some(probe))
                if probe.error.as_ref().is_some_and(|e| e.is_usage_limited())
                    && !probe.superseded
                    && ctx.now_ms.saturating_sub(probe.death_created_ms.unwrap_or_default())
                        < crate::pipeline::rate_limit_recovery::RATE_LIMIT_FALLBACK_TTL_MS
        )
    }

    /// Гейты доставки (как у раунд-промпта мастер-ревьювера): CUP-кап и
    /// пик-окно. Представитель — первая рабочая строка; high-обход только у
    /// девелопера (ревьювер ждёт конца пика, #2206).
    pub(super) fn pair_gate_held(&self, ctx: &PairCtx<'_>, task: &Task, role: &str) -> bool {
        let gate = uwuwu_domain::gate_with_high_bypass(
            task,
            &Action::Spawn {
                slot: slot_of(role),
            },
            ctx.plan.policy,
            *ctx.active_now,
            self.clock.utc_minute(),
            role == DEV_ROLE,
        );
        match gate {
            Gate::Allowed => false,
            Gate::HeldCup { active, cap } => {
                tracing::info!(
                    event = "fast_pair.held_cup",
                    project = %ctx.bp.project,
                    active,
                    cap,
                    "Промпт пары отложен: CUP cap"
                );
                true
            }
            Gate::DeferredPeak => {
                tracing::info!(
                    event = "fast_pair.held_peak",
                    project = %ctx.bp.project,
                    "Промпт пары отложен: пик-окно провайдера"
                );
                true
            }
        }
    }
}
