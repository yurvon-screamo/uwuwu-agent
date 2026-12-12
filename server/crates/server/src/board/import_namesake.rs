//! Тёзки одного номера на доске (#2349 кат-овер): импортёр пропускает
//! строку чужого репозитория — глобальный номер PG не различает issue
//! разных репозиториев, а носитель фабрики адресует только хаб.
//! Живой случай: доска origa держит hub#1028 и origa-repo#1028.

use uwuwu_usecase::RowRef;

/// Чужая тёзка: среди строк номера нет хаб-строки с этим заголовком.
/// Адаптеры без репозитория в RowRef (мок/стенд, repo пуст) не судятся —
/// прежнее поведение импорта.
pub fn foreign_namesake(task_title: &str, rows: &[RowRef], hub_repo: &str) -> bool {
    if rows.iter().all(|r| r.repo.is_empty()) {
        return false;
    }
    !rows
        .iter()
        .any(|r| r.title == task_title && r.repo.eq_ignore_ascii_case(hub_repo))
}

#[cfg(test)]
mod tests {
    use super::foreign_namesake;
    use uwuwu_domain::Status;
    use uwuwu_usecase::RowRef;

    fn row(title: &str, repo: &str) -> RowRef {
        RowRef {
            item_id: "i".to_string(),
            number: 1028,
            title: title.to_string(),
            status: Status::Todo,
            repo: repo.to_string(),
        }
    }

    #[test]
    fn hub_row_imports_foreign_skips() {
        let rows = vec![
            row("Вовлечение юзера", "yurvon-screamo/uwuwu-hub"),
            row("Удалить АДР", "yurvon-screamo/origa"),
        ];
        assert!(!foreign_namesake(
            "Вовлечение юзера",
            &rows,
            "yurvon-screamo/uwuwu-hub"
        ));
        assert!(foreign_namesake(
            "Удалить АДР",
            &rows,
            "yurvon-screamo/uwuwu-hub"
        ));
    }

    #[test]
    fn repo_match_is_case_insensitive() {
        let rows = vec![row("t", "Yurvon-Screamo/UWUWU-HUB")];
        assert!(!foreign_namesake("t", &rows, "yurvon-screamo/uwuwu-hub"));
    }

    #[test]
    fn empty_repo_rows_are_not_judged() {
        let rows = vec![row("t", "")];
        assert!(!foreign_namesake("t", &rows, "yurvon-screamo/uwuwu-hub"));
        assert!(!foreign_namesake("t", &[], "yurvon-screamo/uwuwu-hub"));
    }
}
