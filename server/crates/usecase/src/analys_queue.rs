//! Публичная очередь аналитики (uwuwu#3250, UC-А1): снимок строк в Analys
//! по непрозрачному ID проекта — номер строки и время обновления, без
//! названий проекта, строк, тел и комментариев. Фильтр равен фильтру
//! волны фабричного аналитика (до её сноса): Analys, непустой тайтл,
//! тайтл не из крон-семейства «⏰».

use crate::error::UsecaseResult;
use crate::ports::{Clock, TaskBoardRepo};
use std::sync::Arc;
use uwuwu_domain::{Status, Task};

/// Строка снимка: только номер и время обновления (null — носитель не дал).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AnalysQueueRow {
    pub number: u64,
    pub updated_at_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AnalysQueue {
    pub project_id: String,
    /// Время ответа сервера (мс эпохи).
    pub generated_at_ms: u64,
    pub rows: Vec<AnalysQueueRow>,
}

/// Доска, открытая наружу по своему `public_id` (ключ конфига проекта).
#[derive(Debug, Clone)]
pub struct AnalysQueueBoard {
    pub public_id: String,
    pub board: String,
}

pub struct AnalysQueueUseCase {
    pub board: Arc<dyn TaskBoardRepo>,
    pub boards: Vec<AnalysQueueBoard>,
    pub clock: Arc<dyn Clock>,
}

/// Фильтр очереди — критерий попадания строки в ответ эндпоинта.
pub fn in_analys_queue(t: &Task) -> bool {
    t.status() == Status::Analys && !t.title().is_empty() && !t.title().starts_with('⏰')
}

impl AnalysQueueUseCase {
    /// None — ID неизвестен (в том числе когда его дали именем проекта).
    pub async fn snapshot(&self, public_id: &str) -> UsecaseResult<Option<AnalysQueue>> {
        let Some(target) = self.boards.iter().find(|b| b.public_id == public_id) else {
            return Ok(None);
        };
        let rows = self.board.read_board(&target.board).await?;
        let mut rows: Vec<AnalysQueueRow> = rows
            .iter()
            .filter(|t| in_analys_queue(t))
            .map(|t| AnalysQueueRow {
                number: t.number(),
                updated_at_ms: t.updated_at(),
            })
            .collect();
        rows.sort_by_key(|r| r.number);
        Ok(Some(AnalysQueue {
            project_id: target.public_id.clone(),
            generated_at_ms: self.clock.now_ms(),
            rows,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(n: u64, title: &str, status: Status) -> Task {
        Task::new(n, title.to_string(), status)
    }

    /// Фильтр очереди: Analys с непустым не-крон тайтлом.
    #[test]
    fn queue_filter_matches_wave_filter() {
        assert!(in_analys_queue(&task(1, "Строка", Status::Analys)));
        assert!(!in_analys_queue(&task(2, "", Status::Analys)));
        assert!(!in_analys_queue(&task(3, "⏰ Крон", Status::Analys)));
        assert!(!in_analys_queue(&task(4, "Строка", Status::Todo)));
    }
}
