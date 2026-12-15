//! Гард молчаливого закрытия на прямой записи PG-адаптера (#2497):
//! основной путь судит usecase-гард на общем `close` (MCP `task_close`
//! и UI-кнопка «Закрыть»), а REST override статуса писал Done мимо
//! него. Портовая `w_set_status` умышленно не судится здесь: её
//! единственный Done-вызывающий — usecase `close` под гардом выше
//! (edit-канон ребро в Done не открывает вовсе). Предикат зеркалит
//! usecase-гард без флага отклонения и причины — override их не
//! несёт; выход владельца — кнопка «Закрыть» с причиной или
//! заполнение результата/PR-ячейки обычным PATCH.

use super::PostgresBoard;
use crate::db;
use uwuwu_domain::{BranchName, PrUrl, Status};
use uwuwu_usecase::{UsecaseError, UsecaseResult};

/// Маркер отказа гарда в тексте ошибки: REST-хендлер по нему маппит
/// отказ в 400 (рецепт), а не в 500 (транспорт).
pub(crate) const CLOSE_REFUSAL_MARK: &str = "#2497";

/// Чистый предикат гарда (#2497): зеркало ядра `silent_close_refused`
/// usecase-пути на носителе — цель Done, текущий статус не Done,
/// PR-ячейка и Branch пусты или непарсящи, результат пуст.
pub(crate) fn silent_close_refused(
    target: Status,
    current: Status,
    has_branch: bool,
    has_pr: bool,
    result_empty: bool,
) -> bool {
    let empty_row = !has_branch && !has_pr && result_empty;
    target == Status::Done && current != Status::Done && empty_row
}

impl PostgresBoard {
    /// Проверка закрытия в Done внутри транзакции записи override,
    /// до UPDATE. Цели не-Done выходят без чтения; строки нет —
    /// пропуск (вызывающий сам даст свой not-found на UPDATE).
    pub(crate) async fn guard_silent_close(
        &self,
        tx: &deadpool_postgres::Transaction<'_>,
        number: u64,
        target: Status,
    ) -> UsecaseResult<()> {
        if target != Status::Done {
            return Ok(());
        }
        let row = tx
            .query_opt(
                "SELECT status, branch, pr_url, result FROM tasks WHERE number = $1",
                &[&(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        let Some(row) = row else {
            return Ok(());
        };
        let current = uwuwu_usecase::parse_status(&row.get::<_, String>("status"));
        let branch: Option<String> = row.get("branch");
        let pr_url: Option<String> = row.get("pr_url");
        let result: String = row.get("result");
        let has_branch = branch
            .as_deref()
            .is_some_and(|b| BranchName::parse(b).is_some());
        let has_pr = pr_url.as_deref().is_some_and(|p| PrUrl::parse(p).is_some());
        if silent_close_refused(
            target,
            current,
            has_branch,
            has_pr,
            result.trim().is_empty(),
        ) {
            return Err(UsecaseError::Board(format!(
                "transition → {:?} refused ({CLOSE_REFUSAL_MARK}): the row has an \
                 empty PR cell, an empty Branch and an empty result — silent Done \
                 of a row that never reached development is the loss pattern of \
                 #2379/#2407/#2462; fill the result (Итог section) or the PR \
                 cell/branch and retry, or close explicitly as rejected via the \
                 Close button with a reason",
                uwuwu_usecase::status_name(target)
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Таблица предиката #2497: ядро отказа, обратная сторона
    /// (PR-ячейка, ветка, результат, идемпотентный Done) и чужие цели.
    #[test]
    fn silent_close_refusal_table() {
        let cases = [
            // (target, current, has_branch, has_pr, result_empty, refused)
            (Status::Done, Status::Todo, false, false, true, true),
            (Status::Done, Status::Analys, false, false, true, true),
            (Status::Done, Status::Todo, true, false, true, false),
            (Status::Done, Status::Todo, false, true, true, false),
            (Status::Done, Status::Todo, false, false, false, false),
            (Status::Done, Status::Done, false, false, true, false),
            (Status::UserReview, Status::Todo, false, false, true, false),
            (Status::Deleted, Status::Todo, false, false, true, false),
        ];
        for (target, current, branch, pr, empty, expected) in cases {
            assert_eq!(
                silent_close_refused(target, current, branch, pr, empty),
                expected,
                "target={target:?} current={current:?} branch={branch:?} pr={pr:?} empty={empty}"
            );
        }
    }
}
