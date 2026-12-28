//! Жизнь привязок пары (правила 1 и 8 плана): liveness, пересоздание только
//! на Dead (UC-9 — usage-лимит смертью не считается), гейты доставки,
//! hung-контур (busy без running-джобов и без активности).

use super::{Life, PairCtx, DEV_ROLE};
use crate::error::{UsecaseError, UsecaseResult};
use crate::pipeline::tick::TickUseCase;
use crate::ports::{Liveness, SessionSpec};
use crate::router::Gateway;
use uwuwu_domain::{Agent, AgentSlot, Complexity, Slot, Task};

/// Канонический raw модели привязки: provider/id[#variant] (как у волны #1607).
pub(super) fn model_raw(sm: &uwuwu_domain::SpawnModel) -> String {
    match &sm.variant {
        Some(v) => format!("{}/{}#{v}", sm.model.provider(), sm.model.id()),
        None => format!("{}/{}", sm.model.provider(), sm.model.id()),
    }
}

/// Слот карты моделей для роли пары.
pub(super) fn slot_of(role: &str) -> Slot {
    if role == DEV_ROLE {
        Slot::Dev
    } else {
        Slot::ResultReview
    }
}

/// Номера строк батча в данном статусе (по возрастанию).
pub(super) fn rows_in(rows: &[Task], numbers: &[u64], status: uwuwu_domain::Status) -> Vec<u64> {
    let mut out: Vec<u64> = numbers
        .iter()
        .copied()
        .filter(|n| {
            rows.iter()
                .any(|t| t.number() == *n && t.status() == status)
        })
        .collect();
    out.sort_unstable();
    out
}

/// Снапшот статусов строк батча: «номер:статус» по возрастанию номера.
pub(super) fn snapshot(rows: &[Task], numbers: &[u64]) -> Vec<(u64, String)> {
    let mut out: Vec<(u64, String)> = numbers
        .iter()
        .filter_map(|n| {
            rows.iter()
                .find(|t| t.number() == *n)
                .map(|t| (*n, crate::naming::status_name(t.status()).to_string()))
        })
        .collect();
    out.sort_unstable();
    out
}

/// Статус строки снапшота по номеру.
pub(super) fn snap_status(snap: &[(u64, String)], n: u64) -> Option<&str> {
    snap.iter().find(|(k, _)| *k == n).map(|(_, s)| s.as_str())
}

impl TickUseCase {
    /// Life-проверка привязки роли: Dead → привязка снята (сессия будет
    /// пересоздана, батч в состоянии сохранён); Unknown → проход отложен.
    pub(super) async fn pair_life(&self, ctx: &PairCtx<'_>, gateway: &Gateway, role: &str) -> Life {
        let project = &ctx.bp.project;
        let Some((session, _, _)) = self.state.master_binding(role, project) else {
            return Life::Ready;
        };
        match gateway.liveness(&session).await {
            Liveness::Alive => Life::Ready,
            Liveness::Dead => {
                self.state.clear_master_binding(role, project);
                if let Err(e) = self.state.save() {
                    tracing::warn!(
                        event = "fast_pair.state_save_failed",
                        project = %project,
                        error = %e,
                        "Снятие привязки не персистится"
                    );
                }
                tracing::warn!(
                    event = "fast_pair.session_dead",
                    project = %project,
                    role,
                    session = %session,
                    "Сессия пары удалена — будет пересоздана, батч сохранён (UC-9)"
                );
                Life::Ready
            }
            Liveness::Unknown => {
                tracing::info!(
                    event = "fast_pair.life_unknown",
                    project = %project,
                    role,
                    "Состояние сессии пары неизвестно — проход отложен"
                );
                Life::Defer
            }
        }
    }

    /// Сессия роли или её создание. Модель — карта этапа (Dev / Result
    /// review, regular): одна модель на пару, сложность строки не передаётся.
    pub(super) async fn pair_session(
        &self,
        ctx: &PairCtx<'_>,
        gateway: &Gateway,
        role: &str,
    ) -> UsecaseResult<(String, bool)> {
        let project = &ctx.bp.project;
        if let Some((session, _, _)) = self.state.master_binding(role, project) {
            return Ok((session, false));
        }
        let slot = slot_of(role);
        let agent = Agent::of_slot(slot)
            .ok_or_else(|| UsecaseError::Session("у слота пары нет агента".into()))?;
        let sm = self.models.for_stage(slot, Complexity::Regular);
        let fb = self.models.fallback_for_stage(slot, Complexity::Regular);
        gateway.mcp_preflight(&ctx.bp.checkout).await?;
        let session = crate::spawn_models::create_session_with_fallback(
            gateway,
            &SessionSpec {
                directory: ctx.bp.checkout.clone(),
                title: format!("{} мастер-пара {}", agent.emoji(), project),
                custom_agent: None,
                agent: AgentSlot::Role(agent),
                model: sm.model.clone(),
                variant: sm.variant.clone(),
                bootstrap: false,
            },
            fb.as_ref(),
        )
        .await?;
        self.state
            .set_master_binding(role, project, &session, &model_raw(&sm), &ctx.bp.checkout);
        if let Err(e) = self.state.save() {
            tracing::warn!(
                event = "fast_pair.state_save_failed",
                project = %project,
                error = %e,
                "Привязка не персистится"
            );
        }
        tracing::info!(
            event = "fast_pair.session_created",
            project = %project,
            role,
            session = %session,
            "Сессия мастер-пары создана"
        );
        Ok((session, true))
    }
}
