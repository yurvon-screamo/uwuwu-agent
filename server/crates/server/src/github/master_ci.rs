//! Зонд required CI на голове ветки (uwuwu#2492 срез 2): реализация
//! `MasterCiProbe` у GhPrGateway. Сигнал ограничен classic branch
//! protection — contexts из protection и есть точное множество
//! required ветки; без classic protection вердикт Uncovered, а не
//! тихое Green. Это уже канона PR-вердикта (`classify_required_checks`
//! через GraphQL isRequired покрывает также rulesets).

use super::prgate::GhPrGateway;
use async_trait::async_trait;
use serde_json::Value;
use uwuwu_usecase::{MasterCiHead, MasterCiProbe, MasterCiVerdict, UsecaseError, UsecaseResult};

/// Последний check-run с именем (по started_at лексикографически —
/// ISO-время GitHub сортируется как строка).
fn latest_check_run<'a>(runs: &'a [Value], name: &str) -> Option<&'a Value> {
    runs.iter()
        .filter(|r| r["name"].as_str() == Some(name))
        .max_by(|a, b| {
            a["started_at"]
                .as_str()
                .unwrap_or_default()
                .cmp(b["started_at"].as_str().unwrap_or_default())
        })
}

/// Первый статус с контекстом (combined status отдаёт свежие сверху).
fn first_status<'a>(statuses: &'a [Value], context: &str) -> Option<&'a Value> {
    statuses
        .iter()
        .find(|s| s["context"].as_str() == Some(context))
}

/// Чистая классификация вердикта по списку required и двум источникам
/// состояния (uwuwu#2492): имя из check-runs → вердикт по конклюзии,
/// иначе имя из combined status → по state, нет ни там ни там → Pending.
pub(super) fn classify_master_ci(
    contexts: &[String],
    check_runs: &Value,
    statuses_body: &Value,
) -> MasterCiVerdict {
    let runs: Vec<Value> = check_runs["check_runs"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let statuses: Vec<Value> = statuses_body["statuses"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut failed: Vec<String> = Vec::new();
    let mut urls: Vec<String> = Vec::new();
    let mut pending = false;
    for name in contexts {
        if let Some(run) = latest_check_run(&runs, name) {
            match run["status"].as_str() {
                Some("completed") => match run["conclusion"].as_str() {
                    Some("success") | Some("neutral") | Some("skipped") => {}
                    _ => {
                        failed.push(name.clone());
                        urls.push(run["html_url"].as_str().unwrap_or_default().to_string());
                    }
                },
                _ => pending = true,
            }
        } else if let Some(status) = first_status(&statuses, name) {
            match status["state"].as_str() {
                Some("success") => {}
                Some("failure") | Some("error") => {
                    failed.push(name.clone());
                    urls.push(
                        status["target_url"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                    );
                }
                _ => pending = true,
            }
        } else {
            pending = true;
        }
    }
    if !failed.is_empty() {
        MasterCiVerdict::Red {
            failed_required: failed,
            run_urls: urls,
        }
    } else if pending {
        MasterCiVerdict::Pending
    } else {
        MasterCiVerdict::Green
    }
}

impl GhPrGateway {
    async fn head_sha_inner(&self, repo: &str, branch: &str) -> UsecaseResult<MasterCiHead> {
        let (status, body) = self
            .get_owned(&format!("/repos/{repo}/branches/{branch}"))
            .await?;
        if !status.is_success() {
            return Err(UsecaseError::Pr(format!(
                "master_ci head {branch}: HTTP {status}"
            )));
        }
        match body["commit"]["sha"].as_str() {
            Some(sha) if !sha.is_empty() => Ok(MasterCiHead::Sha(sha.to_string())),
            _ => Err(UsecaseError::Pr(format!(
                "master_ci head {branch}: нет commit.sha в ответе"
            ))),
        }
    }

    async fn master_ci_inner(
        &self,
        repo: &str,
        branch: &str,
        sha: &str,
    ) -> UsecaseResult<MasterCiVerdict> {
        let (status, protection) = self
            .get_owned(&format!("/repos/{repo}/branches/{branch}/protection"))
            .await?;
        if status.as_u16() == 404 {
            return Ok(MasterCiVerdict::Uncovered);
        }
        if !status.is_success() {
            return Err(UsecaseError::Pr(format!(
                "master_ci protection {branch}: HTTP {status}"
            )));
        }
        let contexts: Vec<String> = protection["required_status_checks"]["contexts"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|c| c.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        if contexts.is_empty() {
            return Ok(MasterCiVerdict::Green);
        }
        let (runs_status, runs) = self
            .get_owned(&format!(
                "/repos/{repo}/commits/{sha}/check-runs?per_page=100"
            ))
            .await?;
        if !runs_status.is_success() {
            return Err(UsecaseError::Pr(format!(
                "master_ci check-runs: HTTP {runs_status}"
            )));
        }
        let (status_status, statuses) = self
            .get_owned(&format!("/repos/{repo}/commits/{sha}/status"))
            .await?;
        if !status_status.is_success() {
            return Err(UsecaseError::Pr(format!(
                "master_ci combined status: HTTP {status_status}"
            )));
        }
        Ok(classify_master_ci(&contexts, &runs, &statuses))
    }
}

#[async_trait]
impl MasterCiProbe for GhPrGateway {
    async fn head_sha(&self, project_repo: &str, branch: &str) -> UsecaseResult<MasterCiHead> {
        if self.gate_deferred().is_some() {
            return Ok(MasterCiHead::Deferred);
        }
        match self.head_sha_inner(project_repo, branch).await {
            Ok(head) => Ok(head),
            Err(e) => match self.gate_deferred() {
                Some(()) => Ok(MasterCiHead::Deferred),
                None => Err(e),
            },
        }
    }

    async fn master_ci(
        &self,
        project_repo: &str,
        branch: &str,
        sha: &str,
    ) -> UsecaseResult<MasterCiVerdict> {
        if self.gate_deferred().is_some() {
            return Ok(MasterCiVerdict::Deferred);
        }
        match self.master_ci_inner(project_repo, branch, sha).await {
            Ok(v) => Ok(v),
            Err(e) => match self.gate_deferred() {
                Some(()) => Ok(MasterCiVerdict::Deferred),
                None => Err(e),
            },
        }
    }
}

#[cfg(test)]
#[path = "master_ci_tests.rs"]
mod tests;
