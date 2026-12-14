//! Предохранитель входа в Review на прямых записях PG-адаптера (#2482):
//! основной путь `task_edit` судит usecase-гард #2352/#2422, а прямые
//! записи адаптера (`override_status`, `restore_row_repair`) шли мимо
//! него. Портовая `w_set_status` умышленно не судится здесь: её
//! единственный Review-вызывающий — usecase `edit` под гардом выше, и
//! только usecase знает effective-значения составного патча
//! (статус + PR/automerge одним вызовом). Предикат зеркалит
//! usecase-гард: цель Review, текущий статус не Review, automerge
//! включён, PR-ячейка пуста или непарсяща → громкий отказ с рецептом
//! до UPDATE; строки с заполненной ячейкой и automerge off не
//! задеты, идемпотентный Review → Review не судится.

use super::PostgresBoard;
use crate::db;
use uwuwu_domain::{PrUrl, Status};
use uwuwu_usecase::{UsecaseError, UsecaseResult};

/// Маркер отказа предохранителя в тексте ошибки: REST-хендлеры по нему
/// маппят отказ в 400 (рецепт), а не в 500 (транспорт).
pub(crate) const REVIEW_REFUSAL_MARK: &str = "#2482";

/// Чистый предикат предохранителя (#2482): зеркало ядра
/// `review_entry_guard` usecase-пути без патча и ветки — адаптер
/// судит только носитель.
pub(crate) fn review_entry_refused(
    target: Status,
    current: Status,
    automerge: bool,
    pr_url: Option<&str>,
) -> bool {
    target == Status::UserReview
        && current != Status::UserReview
        && automerge
        && pr_url.is_none_or(|p| PrUrl::parse(p).is_none())
}

impl PostgresBoard {
    /// Проверка входа в Review внутри транзакции записи, до UPDATE.
    /// Цели не-Review выходят без чтения; строки нет — пропуск (вызывающий
    /// сам даст свой not-found на UPDATE).
    pub(crate) async fn guard_review_entry(
        &self,
        tx: &deadpool_postgres::Transaction<'_>,
        number: u64,
        target: Status,
    ) -> UsecaseResult<()> {
        if target != Status::UserReview {
            return Ok(());
        }
        let row = tx
            .query_opt(
                "SELECT status, automerge, pr_url FROM tasks WHERE number = $1",
                &[&(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        let Some(row) = row else {
            return Ok(());
        };
        let current = uwuwu_usecase::parse_status(&row.get::<_, String>("status"));
        let automerge = row.get::<_, bool>("automerge");
        let pr_url: Option<String> = row.get("pr_url");
        if review_entry_refused(target, current, automerge, pr_url.as_deref()) {
            return Err(UsecaseError::Board(format!(
                "transition → {:?} refused ({REVIEW_REFUSAL_MARK}): automerge is on and \
                 the PR cell is empty — the automerge daemon has nothing to \
                 probe/merge; fill the PR cell (the PR URL for a code row, the \
                 wiki artifact URL for a docs-only row), or consciously set \
                 automerge: false first, then retry",
                uwuwu_usecase::status_name(target)
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Таблица предиката #2482: ядро отказа, обратная сторона (URL,
    /// automerge off, идемпотентность) и чужие цели.
    #[test]
    fn review_entry_refusal_table() {
        let cases = [
            // (target, current, automerge, pr, refused)
            (Status::UserReview, Status::Testing, true, None, true),
            (Status::UserReview, Status::Testing, true, Some(""), true),
            (
                Status::UserReview,
                Status::Testing,
                true,
                Some("ftp://example.com/x"),
                true,
            ),
            (
                Status::UserReview,
                Status::Testing,
                true,
                Some("https://github.com/o/r/pull/7"),
                false,
            ),
            (
                Status::UserReview,
                Status::Testing,
                true,
                Some("https://agent.example.com/wiki/a"),
                false,
            ),
            (Status::UserReview, Status::Testing, false, None, false),
            (Status::UserReview, Status::UserReview, true, None, false),
            (Status::InProgress, Status::Testing, true, None, false),
            (Status::Done, Status::Testing, true, None, false),
            (Status::UserReview, Status::Deleted, true, None, true),
        ];
        for (target, current, automerge, pr, expected) in cases {
            assert_eq!(
                review_entry_refused(target, current, automerge, pr),
                expected,
                "target={target:?} current={current:?} automerge={automerge} pr={pr:?}"
            );
        }
    }
}
