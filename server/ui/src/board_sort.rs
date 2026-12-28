//! Порядок задач внутри колонки канбана (#3257): сначала по
//! приоритету (high, medium, low), внутри одного приоритета —
//! по возрастанию номера, старые сверху. Задача без приоритета
//! (или с незнакомым значением) уходит в конец колонки: дыра в
//! данных видна, а не маскируется под medium, который рендер
//! карточки показывает для пустого значения.

use crate::api::TaskRow;

/// Ранг приоритета для сортировки колонки: меньше — выше.
fn priority_rank(priority: &str) -> u8 {
    match priority {
        "high" => 0,
        "medium" => 1,
        "low" => 2,
        _ => 3,
    }
}

/// Колонка доски в порядке отображения (#3257): приоритет по
/// убыванию важности, затем номер по возрастанию.
pub(crate) fn sorted(rows: impl IntoIterator<Item = TaskRow>) -> Vec<TaskRow> {
    let mut rows: Vec<TaskRow> = rows.into_iter().collect();
    rows.sort_by_key(|t| (priority_rank(&t.priority), t.number));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(number: i64, priority: &str) -> TaskRow {
        TaskRow {
            number,
            title: format!("Задача {number}"),
            status: "Todo".into(),
            stage_slot: None,
            kind: Some("feature".into()),
            priority: priority.into(),
            complexity: "regular".into(),
            depth: "full".into(),
        }
    }

    fn numbers(rows: &[TaskRow]) -> Vec<i64> {
        rows.iter().map(|t| t.number).collect()
    }

    /// Приёмка #3257: важные сверху независимо от порядка по id.
    #[test]
    fn priority_groups_high_medium_low() {
        let rows = vec![row(10, "low"), row(30, "medium"), row(20, "high")];
        assert_eq!(numbers(&sorted(rows)), vec![20, 30, 10]);
    }

    /// Приёмка #3257: внутри приоритета старые (меньший id) выше.
    #[test]
    fn within_priority_number_ascending() {
        let rows = vec![
            row(42, "high"),
            row(7, "high"),
            row(9, "low"),
            row(3, "low"),
            row(15, "medium"),
            row(1, "medium"),
        ];
        assert_eq!(numbers(&sorted(rows)), vec![7, 42, 1, 15, 3, 9]);
    }

    /// Без приоритета — в конец колонки, после low; пустая строка
    /// и незнакомое значение пинятся по отдельности.
    #[test]
    fn missing_priority_last() {
        let rows = vec![row(5, ""), row(6, "low")];
        assert_eq!(numbers(&sorted(rows)), vec![6, 5]);
        let rows = vec![row(7, "unknown"), row(6, "low")];
        assert_eq!(numbers(&sorted(rows)), vec![6, 7]);
    }

    /// Сборка колонок доски прогоняет строки через `sorted` в
    /// обычной и детальной ветках: без вызова сортировки порядок
    /// остался бы входным (по номеру с сервера).
    #[test]
    fn board_columns_apply_sorted() {
        let rows = vec![row(10, "low"), row(30, "medium"), row(20, "high")];
        let columns = crate::app_board::board_columns_data(&rows, false);
        let column = columns
            .iter()
            .find(|(_, rows)| rows.iter().any(|t| t.number == 20))
            .expect("колонка с задачей 20");
        assert_eq!(numbers(&column.1), vec![20, 30, 10]);

        let mut in_progress = vec![row(10, "low"), row(30, "medium"), row(20, "high")];
        for t in &mut in_progress {
            t.status = "In Progress".into();
        }
        let columns = crate::app_board::board_columns_data(&in_progress, true);
        let column = columns
            .iter()
            .find(|(_, rows)| rows.iter().any(|t| t.number == 20))
            .expect("подколонка с задачей 20");
        assert_eq!(numbers(&column.1), vec![20, 30, 10]);
    }

    /// Приёмка #3257: смена приоритета двигает задачу в верхнюю
    /// группу при следующем обновлении доски.
    #[test]
    fn priority_change_moves_row_up() {
        let before = vec![row(1, "medium"), row(99, "low")];
        assert_eq!(numbers(&sorted(before)), vec![1, 99]);
        let after = vec![row(1, "medium"), row(99, "high")];
        assert_eq!(numbers(&sorted(after)), vec![99, 1]);
    }
}
