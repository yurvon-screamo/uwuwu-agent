//! Гейт доставки ветки на прямой записи PG-адаптера (#2610, зеркало
//! usecase-гейта): restore удалённой Done-строки воскрешает её в
//! Done мимо основного пути `close` — судит тот же предикат.
//! (REST override статуса удалён master-ом #2608 — второго прямого
//! пути в Done не осталось; проба зовётся ДО транзакции restore,
//! shell не исполняется под открытой транзакцией. У restore
//! объяснённого обхода нет — выход владельца: доставка дельты или
//! кнопка «Закрыть» с причиной основного пути.)

use super::PostgresBoard;
use crate::db;
use uwuwu_domain::{BranchName, PrUrl, Status};
use uwuwu_usecase::{BranchDelivery, UsecaseError, UsecaseResult};

/// Маркер отказа гейта в тексте ошибки: REST-хендлеры по нему маппят
/// отказ в 400 (рецепт), а не в 500 (транспорт).
pub(crate) const DELIVERY_REFUSAL_MARK: &str = "#2610";

/// Чистый предикат «проба нужна» (#2610): цель Done, текущий статус
/// не Done, ветка заполнена, PR-ячейка отсутствует или не-PR-формы.
pub(crate) fn delivery_probe_needed(
    target: Status,
    current: Status,
    has_branch: bool,
    pr_is_pull: bool,
    docs_artifact: bool,
) -> bool {
    if docs_artifact {
        return false;
    }
    target == Status::Done && current != Status::Done && has_branch && !pr_is_pull
}

/// Чистый предикат отказа (#2610): проба понадобилась и не сказала
/// Delivered — Undelivered и Unknown (fail-closed) оба отказывают.
pub(crate) fn delivery_refused(needed: bool, outcome: &BranchDelivery) -> bool {
    needed && !matches!(outcome, BranchDelivery::Delivered)
}

/// Текст отказа PG-зеркала (#2610) с рецептом; Unknown называет
/// причину пробы.
fn delivery_refusal_text(number: u64, branch: &str, outcome: &BranchDelivery) -> String {
    match outcome {
        BranchDelivery::Undelivered { ahead, form, main } => format!(
            "transition → Done refused ({DELIVERY_REFUSAL_MARK}): branch «{branch}» is \
             ahead={ahead} commit(s) ahead of {main} (form={form}) and the PR cell \
             does not hold a pull-request URL — silent Done would lose the \
             undelivered delta (the loss pattern of #2208); open a PR from the \
             branch and return the row to Review, or deliver the delta, or close \
             via the Close button with a reason («кодовой дельты нет / ветка \
             мертва») — row #{number} unchanged"
        ),
        BranchDelivery::Unknown { reason } => format!(
            "transition → Done refused ({DELIVERY_REFUSAL_MARK}): branch delivery \
             probe for «{branch}» is unavailable — {reason} (fail-closed: an \
             unprobed branch is not assumed delivered); retry when the executor \
             is reachable, open a PR from the branch and return the row to \
             Review, or close via the Close button with a reason («кодовой \
             дельты нет / ветка мертва») — row #{number} unchanged"
        ),
        BranchDelivery::Delivered => format!(
            "transition → Done refused ({DELIVERY_REFUSAL_MARK}): branch «{branch}» \
             reported delivered — refusal text has no outcome to name"
        ),
    }
}

impl PostgresBoard {
    /// prev_status строки (раунд чтения restore до транзакции:
    /// проба гейта #2610 обязана состояться до её открытия).
    pub(crate) async fn prev_status_of(&self, number: u64) -> UsecaseResult<Option<String>> {
        let client = db::checkout(&self.pool, "board.delivery_guard")
            .await
            .map_err(db::map_err)?;
        let row = client
            .query_opt(
                "SELECT prev_status FROM tasks WHERE number = $1",
                &[&(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        Ok(row.and_then(|r| r.get::<_, Option<String>>("prev_status")))
    }

    /// Гейт доставки перед транзакцией restore (#2610):
    /// цели не-Done и строки вне предиката выходят без пробы;
    /// строки нет — пропуск (вызывающий даст свой not-found).
    pub(crate) async fn guard_branch_delivery(
        &self,
        number: u64,
        target: Status,
    ) -> UsecaseResult<()> {
        if target != Status::Done {
            return Ok(());
        }
        let client = db::checkout(&self.pool, "board.delivery_guard")
            .await
            .map_err(db::map_err)?;
        let row = client
            .query_opt(
                "SELECT project, status, branch, pr_url, kind FROM tasks WHERE number = $1",
                &[&(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        let Some(row) = row else {
            return Ok(());
        };
        let project: String = row.get("project");
        let current = uwuwu_usecase::parse_status(&row.get::<_, String>("status"));
        let branch: Option<String> = row.get("branch");
        let pr_url: Option<String> = row.get("pr_url");
        let branch_name = branch
            .as_deref()
            .and_then(BranchName::parse)
            .map(|b| b.as_str().to_string());
        let pr_is_pull = pr_url
            .as_deref()
            .and_then(PrUrl::parse)
            .is_some_and(|p| p.is_pull());
        let Some(branch) = branch_name else {
            return Ok(());
        };
        // Docs-строка с http(s)-артефактом в ячейке — не судится (uwuwu#3570).
        let docs_artifact = row
            .get::<_, Option<String>>("kind")
            .is_some_and(|k| k.trim().eq_ignore_ascii_case("docs"))
            && pr_url.is_some()
            && !pr_is_pull;
        if !delivery_probe_needed(target, current, true, pr_is_pull, docs_artifact) {
            return Ok(());
        }
        let outcome = match self.delivery_probe_arc() {
            Some(probe) => {
                let board = self
                    .boards
                    .iter()
                    .find(|(p, _)| p == &project)
                    .map(|(_, b)| b.clone());
                match board {
                    Some(board) => {
                        probe
                            .probe(&board, &branch, number, pr_url.as_deref())
                            .await
                    }
                    None => BranchDelivery::Unknown {
                        reason: format!("no board mapped for project «{project}»"),
                    },
                }
            }
            None => BranchDelivery::Unknown {
                reason: "delivery probe is not wired for this board".to_string(),
            },
        };
        if delivery_refused(true, &outcome) {
            return Err(UsecaseError::Board(delivery_refusal_text(
                number, &branch, &outcome,
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Таблица предиката #2610 на PG-зеркале: ядро отказа и обратная
    /// сторона (PR-форма, без ветки, идемпотентный Done, чужие цели).
    #[test]
    fn delivery_guard_table() {
        let cases = [
            // (target, current, has_branch, pr_is_pull, needed)
            (Status::Done, Status::InProgress, true, false, true),
            (Status::Done, Status::Todo, true, false, true),
            (Status::Done, Status::Done, true, false, false),
            (Status::Done, Status::InProgress, false, false, false),
            (Status::Done, Status::InProgress, true, true, false),
            (Status::InProgress, Status::Todo, true, false, false),
            (Status::Deleted, Status::Deleted, true, false, false),
        ];
        for (target, current, branch, pull, expected) in cases {
            assert_eq!(
                delivery_probe_needed(target, current, branch, pull, false),
                expected,
                "target={target:?} current={current:?} branch={branch} pull={pull}"
            );
        }
        assert!(!delivery_probe_needed(
            Status::Done,
            Status::UserReview,
            true,
            false,
            true
        ));
        let undelivered = BranchDelivery::Undelivered {
            ahead: 1,
            form: "remote".to_string(),
            main: "master".to_string(),
        };
        let unknown = BranchDelivery::Unknown {
            reason: "fetch".to_string(),
        };
        assert!(delivery_refused(true, &undelivered), "ahead>0 отказывает");
        assert!(delivery_refused(true, &unknown), "Unknown — fail-closed");
        assert!(!delivery_refused(true, &BranchDelivery::Delivered));
        assert!(!delivery_refused(false, &undelivered), "вне гейта не судим");
    }
}
