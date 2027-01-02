//! Гейт доставки ветки на закрытии (#2610): расширение семейства
//! гарда молчаливого Done (#2497). Строка с заполненной веткой и
//! не-PR-формой PR-ячейки молча в Done не закрывается, пока проба
//! доставки (порт `BranchDeliveryProbe`, факт на исполнителе) не
//! сказала «доставлено»: недоставленные коммиты на ветке — ровно
//! потерянный тест-пин инстанса #2208. Проба зовётся только в
//! точке решения (заполненная ветка, не-PR-форма, необъяснённое
//! закрытие, текущая не Done) — обычный путь с PR пробу не
//! оплачивает никогда; Unknown — fail-closed с названной причиной
//! (санкция владельца 16.12.2026), выход — объяснённое закрытие.

use super::*;
use crate::ports::{BranchDelivery, IssueView};

/// Маркер отказа гейта доставки (#2610) в тексте ошибки: REST-хендлеры
/// по нему маппят отказ в 400 (рецепт), не в 500 (транспорт) —
/// зеркало `CLOSE_REFUSAL_MARK` (#2497).
pub(crate) const DELIVERY_REFUSAL_MARK: &str = "#2610";

/// Нужна ли проба доставки: необъяснённое закрытие, текущая строка
/// не Done (идемпотентность повтора), ветка заполнена, PR-ячейка
/// отсутствует или не-PR-формы. Тип строки не судится — решает
/// факт ahead (граница класса, санкция владельца 16.12.2026). Одно
/// исключение (слово владельца 02.01.2027, uwuwu#3570): docs-строка с
/// http(s)-артефактом в PR-ячейке (docs-only финиш, вики-артефакт —
/// носитель результата) — проба не нужна: ahead общих веток батча не
/// дельта строки, «Закрыть» без причины должен работать.
pub(super) fn delivery_probe_needed(
    explained: bool,
    current: Status,
    has_branch: bool,
    pr_is_pull: bool,
    docs_artifact: bool,
) -> bool {
    if docs_artifact {
        return false;
    }
    !explained && current != Status::Done && has_branch && !pr_is_pull
}

/// Отказ гейта: проба понадобилась и не сказала Delivered —
/// Undelivered (ahead больше нуля) и Unknown (fail-closed).
pub(super) fn delivery_refused(needed: bool, outcome: &BranchDelivery) -> bool {
    needed && !matches!(outcome, BranchDelivery::Delivered)
}

/// Текст отказа гейта доставки (#2610) с рецептом трёх легальных
/// путей; Unknown-исход называет причину пробы.
pub(super) fn delivery_refusal_text(number: u64, branch: &str, outcome: &BranchDelivery) -> String {
    match outcome {
        BranchDelivery::Undelivered { ahead, form, main } => format!(
            "close #{number} refused ({DELIVERY_REFUSAL_MARK}): branch «{branch}» is \
             ahead={ahead} commit(s) ahead of {main} (form={form}) and the PR cell does not \
             hold a pull-request URL — silent Done would lose the undelivered delta \
             (the loss pattern of #2208); open a PR from the branch and return the \
             row to Review, or deliver the delta, or close explicitly with a \
             reason (task_close not_planned: true / UI Close with reason: \
             «кодовой дельты нет / ветка мертва»)"
        ),
        BranchDelivery::Unknown { reason } => format!(
            "close #{number} refused ({DELIVERY_REFUSAL_MARK}): branch delivery \
             probe for «{branch}» is unavailable — {reason} (fail-closed: an \
             unprobed branch is not assumed delivered); retry when the executor \
             is reachable, open a PR from the branch and return the row to \
             Review, or close explicitly with a reason (task_close \
             not_planned: true / UI Close with reason: «кодовой дельты нет / \
             ветка мертва»)"
        ),
        BranchDelivery::Delivered => format!(
            "close #{number} refused ({DELIVERY_REFUSAL_MARK}): branch «{branch}» \
             reported delivered — refusal text has no outcome to name"
        ),
    }
}

impl TaskWriteUseCase {
    /// Гейт доставки ветки (#2610) по свежему чтению строки из
    /// `guard_silent_close`: проба зовётся только по предикату
    /// `delivery_probe_needed`; доска без подключённой пробы —
    /// Unknown с названной причиной (fail-closed), не пропуск.
    pub(super) async fn guard_branch_delivery(
        &self,
        board: &str,
        number: u64,
        view: &IssueView,
    ) -> UsecaseResult<()> {
        let pr_is_pull = view.task.pr().is_some_and(|u| u.is_pull());
        let Some(branch) = view.task.branch().map(|b| b.as_str().to_string()) else {
            return Ok(());
        };
        let docs_artifact = view.task.kind() == Some(uwuwu_domain::TaskType::Docs)
            && view.task.pr().is_some_and(|u| !u.is_pull());
        if !delivery_probe_needed(false, view.task.status(), true, pr_is_pull, docs_artifact) {
            return Ok(());
        }
        let outcome = match self.board.delivery_probe(board) {
            Some(probe) => {
                probe
                    .probe(board, &branch, number, view.task.pr().map(|u| u.as_str()))
                    .await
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
#[path = "delivery_guard_tests.rs"]
mod tests;
