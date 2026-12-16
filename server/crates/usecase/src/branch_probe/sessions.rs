//! Сессионная гигиена пробы (#2610): self-reap утёкших
//! bootstrap-сессий перед своей и гашение своей при любом
//! исходе. Вынесено из branch_probe.rs под лимит размера.

use super::parse::reapable;
use super::remote::probe_remote;
use super::sequence::{probe_in, Attempt};
use super::{branch_probe_title, GatewayBranchProbe, DELETE_ATTEMPTS, REAP_MARGIN_MS};
use crate::ports::SessionSpec;
use crate::router::Gateway;
use uwuwu_domain::AgentSlot;

impl GatewayBranchProbe {
    /// Self-reap утёкших probe-сессий этой доски (план #2610 раунд 2):
    /// точный титул, не busy, старше бюджета пробы с запасом. Листинг
    /// недоступен — проба идёт дальше (рип — гигиена, не вердикт).
    pub(super) async fn reap_stale_probes(&self, gateway: &Gateway, board: &str) {
        let Ok(list) = gateway.list_sessions().await else {
            tracing::warn!(
                event = "branch_probe.list_failed",
                board,
                "Список сессий недоступен — self-reap пропущен, проба продолжается"
            );
            return;
        };
        let title = branch_probe_title(board);
        let now = self.clock.now_ms();
        let stale_after = self.deadline_ms.saturating_add(REAP_MARGIN_MS);
        for s in &list {
            if !reapable(s, &title, now, stale_after) {
                continue;
            }
            if let Err(e) = gateway.delete_session(&s.id).await {
                tracing::warn!(
                    event = "branch_probe.reap_failed",
                    board,
                    session = %s.id,
                    error = %e,
                    "Протухшая probe-сессия не снесена — попробует следующая проба"
                );
            }
        }
    }

    /// Гашение своей сессии с ретраями — при любом исходе пробы;
    /// итог громко в лог (утёкшую снесёт self-reap следующей пробы).
    pub(super) async fn delete_probe_session(&self, gateway: &Gateway, board: &str, session: &str) {
        for attempt in 1..=DELETE_ATTEMPTS {
            match gateway.delete_session(session).await {
                Ok(()) => return,
                Err(e) if attempt < DELETE_ATTEMPTS => {
                    tracing::warn!(
                        event = "branch_probe.delete_retry",
                        board,
                        attempt,
                        error = %e,
                        "Гашение probe-сессии не прошло — ретрай"
                    );
                }
                Err(e) => {
                    tracing::warn!(
                        event = "branch_probe.not_deleted",
                        board,
                        session,
                        error = %e,
                        "Probe-сессия не погашена — снесёт self-reap следующей пробы"
                    );
                }
            }
        }
    }
    /// Одна попытка в чекауте `directory`: bootstrap-сессия,
    /// примитивная цепочка, гашение сессии при любом исходе.
    pub(super) async fn attempt_in_dir(
        &self,
        gateway: &Gateway,
        board: &str,
        directory: &str,
        branch: &str,
        remote_url: Option<&str>,
    ) -> Attempt {
        let session = match gateway
            .create_session(&SessionSpec {
                directory: directory.to_string(),
                title: branch_probe_title(board),
                custom_agent: None,
                agent: AgentSlot::Default,
                model: self.boot_model.model.clone(),
                variant: self.boot_model.variant.clone(),
                bootstrap: true,
            })
            .await
        {
            Ok(id) => id,
            Err(e) => {
                return Attempt::ShellFailed(format!("probe session create failed: {e}"));
            }
        };
        let attempt = match remote_url {
            Some(url) => probe_remote(gateway, &session, url, branch, self.deadline_ms).await,
            None => probe_in(gateway, &session, branch, self.deadline_ms).await,
        };
        self.delete_probe_session(gateway, board, &session).await;
        attempt
    }
}
