//! Реестр целей проекта: open milestones hub-репо (#1216). Проект —
//! префикс `[проект]` в тайтле milestone (лейблов у milestones нет).
//! open = в работе, closed = достигнута; пишет владелец в UI, агент
//! читает перед работой над задачей (правило AGENTS.md).

use crate::error::ViewError;
use async_trait::async_trait;
use std::sync::Arc;

/// Одна открытая цель: номер и тайтл носителя (без проектного
/// префикса) + первая содержательная строка описания (суть).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Goal {
    pub number: u64,
    pub title: String,
    pub gist: String,
}

/// Порт чтения целей — носитель скрыт от юзкейса (домен не знает
/// носитель: сегодня milestones GitHub, завтра — что решит владелец).
#[async_trait]
pub trait GoalsRepo: Send + Sync {
    /// Открытые цели проекта.
    async fn open_goals(&self, project: &str) -> crate::UsecaseResult<Vec<Goal>>;
}

/// Первая содержательная строка тела — суть цели; пустое тело → пустой
/// gist. Длинная строка обрезается до [api] goal_gist_glyphs с «…».
pub fn gist_of(body: &str) -> String {
    let line = body
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if line.chars().count() <= crate::runtime_values::goal_gist_glyphs() {
        return line.to_string();
    }
    let mut cut: String = line
        .chars()
        .take(crate::runtime_values::goal_gist_glyphs())
        .collect();
    cut.push('…');
    cut
}

/// Форматер реестра целей — контракт MCP goal_list. Проекты конвейера
/// и URL фильтра (носитель) приходят снаружи: домен не строит адрес.
pub struct GoalsView {
    repo: Arc<dyn GoalsRepo>,
    /// Проекты конвейера (конфиг сервера).
    projects: Vec<String>,
    /// URL реестра целей в UI носителя (milestones hub).
    carrier_url: String,
}

impl GoalsView {
    pub fn new(repo: Arc<dyn GoalsRepo>, projects: Vec<String>, carrier_url: String) -> Self {
        Self {
            repo,
            projects,
            carrier_url,
        }
    }

    /// Markdown-реестр целей проекта: «- #N title — суть». Пусто →
    /// подсказка про носитель и URL реестра. Проект вне конфига —
    /// честный NotFound (паттерн TaskView::list).
    pub async fn list(&self, project: &str) -> Result<String, ViewError> {
        if !self.projects.iter().any(|p| p == project) {
            return Err(ViewError::NotFound(format!(
                "project «{project}» is not in the pipeline config"
            )));
        }
        let goals = self.repo.open_goals(project).await?;
        if goals.is_empty() {
            if self.carrier_url.is_empty() {
                return Ok(
                    "no goals set for the project (maintained by the owner in the UI)".to_string(),
                );
            }
            return Ok(format!(
                "no goals set for the project (the carrier: hub-repo milestones; \
                 maintained by the owner in the UI: {})",
                self.carrier_url
            ));
        }
        Ok(goals
            .iter()
            .map(|g| {
                if g.gist.is_empty() {
                    format!("- #{} {}", g.number, g.title)
                } else {
                    format!("- #{} {} — {}", g.number, g.title, g.gist)
                }
            })
            .collect::<Vec<_>>()
            .join("\n"))
    }
}

#[cfg(test)]
#[path = "goals_tests.rs"]
mod goals_tests;
