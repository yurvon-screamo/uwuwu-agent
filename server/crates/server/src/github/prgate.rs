//! PR-шлюз проекта: GitHub REST (пробы/мерж) — реализация PrGateway.

use super::http_timeout;
use async_trait::async_trait;
use serde_json::{json, Value};
use uwuwu_usecase::{PrGateway, PrProbe, PrState};
use uwuwu_usecase::{UsecaseError, UsecaseResult};

pub struct GhPrGateway {
    token: String,
    http: reqwest::Client,
}

/// owner/repo/number из URL PR (github.com/owner/repo/pull/N).
/// Строгая форма PR-URL: literal github.com/{owner}/{repo}/pull/{number}.
/// Остальные http(s)-URL (issues/blob/чужой-вендор) — None: probe/merge
/// не пробуют чужие сущности по числовым сегментам пути (#1155).
pub fn parse_pr_url(url: &str) -> Option<(String, String, u64)> {
    let rest = url.trim().strip_prefix("https://github.com/")?;
    let mut parts = rest.trim_end_matches('/').split('/');
    let owner = parts.next()?.to_string();
    let repo = parts.next()?.to_string();
    if parts.next()? != "pull" {
        return None;
    }
    let number = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((owner, repo, number))
}

/// GraphQL-запрос required-чеков PR. `isRequired` — то же понятие, что
/// GitHub проверяет при мерже (classic branch protection и rulesets);
/// REST `/check-runs` такого поля не отдаёт. node id PR нужен аргументом
/// поля, он читается из ответа `GET /pulls/{n}`.
const REQUIRED_CHECKS_QUERY: &str = r#"
query PrRequiredChecks($owner: String!, $repo: String!, $number: Int!, $prId: ID!) {
  repository(owner: $owner, name: $repo) {
    pullRequest(number: $number) {
      statusCheckRollup {
        contexts(first: 100) {
          pageInfo { hasNextPage }
          nodes {
            __typename
            ... on CheckRun {
              name
              isRequired(pullRequestId: $prId)
              status
              conclusion
            }
            ... on StatusContext {
              context
              isRequired(pullRequestId: $prId)
              state
            }
          }
        }
      }
    }
  }
}
"#;

/// Узлы `statusCheckRollup.contexts` → вердикт по required-чекам:
/// Some(true) — все required зелёные (или required-чеков нет),
/// Some(false) — красный, None — required ещё в работе или узел неизвестного типа.
/// Не-required чеки (например, CodeQL) в вердикт не входят: они не
/// блокируют мерж по правилам GitHub, поэтому не должны возвращать
/// строку в работу (origa#2052).
fn classify_required_checks(contexts: &[Value]) -> Option<bool> {
    let mut any_red = false;
    for node in contexts {
        if node["isRequired"].as_bool() != Some(true) {
            continue;
        }
        match node["__typename"].as_str() {
            Some("CheckRun") => match node["status"].as_str() {
                Some("COMPLETED") => match node["conclusion"].as_str() {
                    Some("SUCCESS") | Some("NEUTRAL") | Some("SKIPPED") => {}
                    Some(_) => any_red = true,
                    None => return None,
                },
                _ => return None,
            },
            Some("StatusContext") => match node["state"].as_str() {
                Some("SUCCESS") => {}
                Some("FAILURE") | Some("ERROR") => any_red = true,
                _ => return None,
            },
            // Неизвестный узел не трактуем как зелёный: лучше pending,
            // чем ложный мерж по неполному вердикту.
            _ => return None,
        }
    }
    Some(!any_red)
}

/// Общий разбор ответа GitHub: классификация 403/429 и не-JSON —
/// громкая ошибка с адресом вызова; пустое тело — Null (как в REST,
/// так и в GraphQL-ветке адаптера).
fn decode_response(
    status: reqwest::StatusCode,
    headers: reqwest::header::HeaderMap,
    text: String,
    context: &str,
) -> UsecaseResult<Value> {
    if let Some(fail) = crate::gherr::classify(status, &headers) {
        return Err(UsecaseError::Pr(format!("{context}: {fail}")));
    }
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
}

impl GhPrGateway {
    pub fn new(token: String) -> Self {
        Self {
            token,
            http: reqwest::Client::builder()
                .user_agent(concat!("uwuwu-server/", env!("CARGO_PKG_VERSION")))
                .timeout(http_timeout())
                .build()
                .expect("reqwest client"),
        }
    }

    async fn get(&self, path: &str) -> UsecaseResult<(reqwest::StatusCode, Value)> {
        let resp = self
            .http
            .get(format!("https://api.github.com{path}"))
            .bearer_auth(&self.token)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
            .map_err(|e| UsecaseError::Pr(format!("transport {path}: {e}")))?;
        let status = resp.status();
        let headers = resp.headers().clone();
        let text = resp
            .text()
            .await
            .map_err(|e| UsecaseError::Pr(format!("body {path}: {e}")))?;
        let value = decode_response(status, headers, text, &format!("pr gate {path}"))?;
        Ok((status, value))
    }

    async fn graphql(&self, query: &str, variables: Value) -> UsecaseResult<Value> {
        let resp = self
            .http
            .post("https://api.github.com/graphql")
            .bearer_auth(&self.token)
            .header("Accept", "application/vnd.github+json")
            .json(&json!({ "query": query, "variables": variables }))
            .send()
            .await
            .map_err(|e| UsecaseError::Pr(format!("graphql transport: {e}")))?;
        let status = resp.status();
        let headers = resp.headers().clone();
        let text = resp
            .text()
            .await
            .map_err(|e| UsecaseError::Pr(format!("graphql body: {e}")))?;
        let body = decode_response(status, headers, text, "pr gate graphql")?;
        if !status.is_success() {
            return Err(UsecaseError::Pr(format!("pr gate graphql: HTTP {status}")));
        }
        if let Some(fail) = crate::gherr::classify_gql_errors(&body) {
            return Err(UsecaseError::Pr(format!("pr gate graphql: {fail}")));
        }
        if let Some(errors) = body["errors"].as_array().filter(|e| !e.is_empty()) {
            return Err(UsecaseError::Pr(format!(
                "pr gate graphql errors: {}",
                errors[0]["message"].as_str().unwrap_or("unknown")
            )));
        }
        Ok(body)
    }

    /// CI-вердикт по required-чекам PR: Some(true) — зелёный,
    /// Some(false) — красный, None — required ещё в работе (pending).
    /// Не-required чеки в вердикт не входят — GitHub и так не ждёт их
    /// при мерже (origa#2052).
    async fn ci_verdict(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
        pr_node_id: &str,
    ) -> UsecaseResult<Option<bool>> {
        let body = self
            .graphql(
                REQUIRED_CHECKS_QUERY,
                json!({
                    "owner": owner,
                    "repo": repo,
                    "number": number,
                    "prId": pr_node_id,
                }),
            )
            .await?;
        let contexts = &body["data"]["repository"]["pullRequest"]["statusCheckRollup"]["contexts"];
        if contexts["pageInfo"]["hasNextPage"].as_bool() == Some(true) {
            // больше страницы чеков — вердикт неполный, лучше pending
            return Ok(None);
        }
        let nodes = contexts["nodes"].as_array().cloned().unwrap_or_default();
        Ok(classify_required_checks(&nodes))
    }

    async fn probe_pull(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
    ) -> UsecaseResult<Option<PrState>> {
        let (status, pr) = self
            .get(&format!("/repos/{owner}/{repo}/pulls/{number}"))
            .await?;
        if status.as_u16() == 404 {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(UsecaseError::Pr(format!(
                "probe pulls/{number}: HTTP {status}"
            )));
        }
        if pr["merged"].as_bool() == Some(true) {
            return Ok(Some(PrState::Merged));
        }
        if pr["state"].as_str() == Some("closed") {
            return Ok(Some(PrState::Closed));
        }
        // mergeable=null — GitHub ещё считает: pending, не ложный конфликт
        // (#1232: прежний `unwrap_or(false)` давал ложный bounce)
        let Some(mergeable) = pr["mergeable"].as_bool() else {
            return Ok(Some(PrState::Pending));
        };
        let pr_node_id = pr["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| UsecaseError::Pr(format!("probe pulls/{number}: нет node id")))?;
        let Some(ci_green) = self.ci_verdict(owner, repo, number, pr_node_id).await? else {
            return Ok(Some(PrState::Pending));
        };
        Ok(Some(PrState::Open {
            mergeable,
            ci_green,
        }))
    }

    async fn probe_by_branch(
        &self,
        repo: &str,
        branch: &str,
    ) -> UsecaseResult<Option<(u64, PrState)>> {
        let (owner, name) = repo
            .split_once('/')
            .ok_or_else(|| UsecaseError::Pr(format!("repo в форме owner/name: {repo}")))?;
        // state=all, не open (#1519, ревью Common): смерженный руками PR при
        // пустой/протухшей ячейке обязан классифицироваться Merged — no-op
        // «строка ждёт владельца», а не bounce «PR не найден» (шторм-кейс
        // #1424: тики стоят, владелец мержит руками)
        let (status, list) = self
            .get(&format!(
                "/repos/{repo}/pulls?head={owner}:{branch}&state=all"
            ))
            .await?;
        if !status.is_success() {
            return Err(UsecaseError::Pr(format!(
                "probe by branch {branch}: HTTP {status}"
            )));
        }
        let items: Vec<(u64, bool)> = list
            .as_array()
            .map(|l| {
                l.iter()
                    .filter_map(|p| {
                        let number = p["number"].as_u64()?;
                        let state = p["state"].as_str() == Some("open");
                        Some((number, state))
                    })
                    .collect()
            })
            .unwrap_or_default();
        match pick_branch_pr(&items) {
            Some(n) => Ok(self.probe_pull(owner, name, n).await?.map(|s| (n, s))),
            None => Ok(None),
        }
    }
}

/// Выбор PR веточной пробы из ответа state=all (#1519, ревью Common):
/// открытый предпочтительнее закрытых/смерженных (ветка могла пережить
/// закрытый PR и получить новый); иначе первый из списка — свежайший.
/// Чистая функция — пин классификации без HTTP (ADR-110).
fn pick_branch_pr(items: &[(u64, bool)]) -> Option<u64> {
    items
        .iter()
        .find(|(_, open)| *open)
        .or_else(|| items.first())
        .map(|(n, _)| *n)
}

#[async_trait]
impl PrGateway for GhPrGateway {
    async fn probe(
        &self,
        project_repo: &str,
        pr_url: Option<&str>,
        branch: Option<&str>,
    ) -> UsecaseResult<PrProbe> {
        if let Some(url) = pr_url.filter(|u| !u.is_empty()) {
            if let Some((owner, repo, number)) = parse_pr_url(url) {
                if let Some(state) = self.probe_pull(&owner, &repo, number).await? {
                    return Ok(PrProbe {
                        state,
                        url: Some(url.to_string()),
                    });
                }
            }
        }
        if let Some(branch) = branch.filter(|b| !b.is_empty()) {
            if let Some((number, state)) = self.probe_by_branch(project_repo, branch).await? {
                return Ok(PrProbe {
                    state,
                    url: Some(format!("https://github.com/{project_repo}/pull/{number}")),
                });
            }
        }
        Ok(PrProbe {
            state: PrState::Missing,
            url: None,
        })
    }

    async fn merge(&self, project_repo: &str, pr_url: &str) -> UsecaseResult<()> {
        let Some((owner, repo, number)) = parse_pr_url(pr_url) else {
            return Err(UsecaseError::Pr(format!(
                "мерж: PR-URL не парсится: {pr_url}"
            )));
        };
        let resp = self
            .http
            .put(format!(
                "https://api.github.com/repos/{owner}/{repo}/pulls/{number}/merge"
            ))
            .bearer_auth(&self.token)
            .header("Accept", "application/vnd.github+json")
            .json(&json!({ "merge_method": "merge" }))
            .send()
            .await
            .map_err(|e| UsecaseError::Pr(format!("merge transport: {e}")))?;
        let status = resp.status();
        let headers = resp.headers().clone();
        if let Some(fail) = crate::gherr::classify(status, &headers) {
            return Err(UsecaseError::Pr(format!("merge #{number}: {fail}")));
        }
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(UsecaseError::Pr(format!(
                "merge #{number}: HTTP {status}: {}",
                text.chars().take(120).collect::<String>()
            )));
        }
        let _ = project_repo;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_branch_pr_prefers_open_over_closed() {
        // #1519, ревью Common: state=all — открытый PR предпочтительнее
        // закрытых/смерженных предшественников той же ветки
        assert_eq!(pick_branch_pr(&[(7, false), (9, true)]), Some(9));
        assert_eq!(pick_branch_pr(&[(9, true), (7, false)]), Some(9));
        // открытых нет — первый из списка (свежайший смерженный/закрытый)
        assert_eq!(pick_branch_pr(&[(7, false)]), Some(7));
        assert_eq!(pick_branch_pr(&[]), None);
    }

    #[test]
    fn parses_pr_urls() {
        assert_eq!(
            parse_pr_url("https://github.com/yurvon-screamo/uwuwu-agent/pull/293"),
            Some(("yurvon-screamo".into(), "uwuwu-agent".into(), 293))
        );
        assert_eq!(parse_pr_url("https://github.com/a/b/pull/x"), None);
        assert_eq!(parse_pr_url("мусор"), None);
    }

    #[test]
    fn no_required_checks_is_green() {
        // CI выключен/репо без правил — GitHub не ждёт чеков при мерже
        assert_eq!(classify_required_checks(&[]), Some(true));
    }

    #[test]
    fn required_success_skipped_neutral_is_green() {
        let contexts = vec![
            json!({ "__typename": "CheckRun", "isRequired": true, "status": "COMPLETED", "conclusion": "SUCCESS" }),
            json!({ "__typename": "CheckRun", "isRequired": true, "status": "COMPLETED", "conclusion": "SKIPPED" }),
            json!({ "__typename": "CheckRun", "isRequired": true, "status": "COMPLETED", "conclusion": "NEUTRAL" }),
        ];
        assert_eq!(classify_required_checks(&contexts), Some(true));
    }

    #[test]
    fn required_failure_is_red() {
        let contexts = vec![
            json!({ "__typename": "CheckRun", "isRequired": true, "status": "COMPLETED", "conclusion": "SUCCESS" }),
            json!({ "__typename": "CheckRun", "isRequired": true, "status": "COMPLETED", "conclusion": "FAILURE" }),
        ];
        assert_eq!(classify_required_checks(&contexts), Some(false));
    }

    #[test]
    fn required_unfinished_is_pending() {
        // queued/in_progress — вердикт следующего прогона, не зелёный
        let contexts = vec![
            json!({ "__typename": "CheckRun", "isRequired": true, "status": "COMPLETED", "conclusion": "SUCCESS" }),
            json!({ "__typename": "CheckRun", "isRequired": true, "status": "IN_PROGRESS" }),
        ];
        assert_eq!(classify_required_checks(&contexts), None);
        let queued = vec![json!({
            "__typename": "CheckRun",
            "isRequired": true,
            "status": "QUEUED",
            "conclusion": null
        })];
        assert_eq!(classify_required_checks(&queued), None);
    }

    #[test]
    fn unrequired_red_and_pending_checks_do_not_block_merge() {
        // CodeQL (и любой другой не-required чек) не должен ни краснить,
        // ни откладывать вердикт — иначе лёгкий пуш ждёт его ран (origa#2052)
        let contexts = vec![
            json!({ "__typename": "CheckRun", "name": "CI Gate", "isRequired": true, "status": "COMPLETED", "conclusion": "SUCCESS" }),
            json!({ "__typename": "CheckRun", "name": "CodeQL", "isRequired": false, "status": "COMPLETED", "conclusion": "FAILURE" }),
            json!({ "__typename": "CheckRun", "name": "Docker Build", "isRequired": false, "status": "IN_PROGRESS" }),
        ];
        assert_eq!(classify_required_checks(&contexts), Some(true));
    }

    #[test]
    fn required_status_context_classified_by_state() {
        let green = vec![json!({
            "__typename": "StatusContext",
            "context": "qlty check",
            "isRequired": true,
            "state": "SUCCESS"
        })];
        assert_eq!(classify_required_checks(&green), Some(true));
        let red = vec![json!({
            "__typename": "StatusContext",
            "context": "legacy gate",
            "isRequired": true,
            "state": "ERROR"
        })];
        assert_eq!(classify_required_checks(&red), Some(false));
        let pending = vec![json!({
            "__typename": "StatusContext",
            "context": "legacy gate",
            "isRequired": true,
            "state": "PENDING"
        })];
        assert_eq!(classify_required_checks(&pending), None);
    }

    #[test]
    fn unknown_required_node_is_pending() {
        // будущий тип чека не должен молча считаться зелёным
        let contexts = vec![json!({ "__typename": "FutureCheck", "isRequired": true })];
        assert_eq!(classify_required_checks(&contexts), None);
    }

    #[test]
    fn rejects_non_pull_urls() {
        // #1155: артефакт/чужие сущности не пробуются как PR
        assert_eq!(
            parse_pr_url("https://github.com/a/b/issues/52"),
            None,
            "issue-URL — не PR"
        );
        assert_eq!(
            parse_pr_url("https://github.com/a/b/blob/main/docs/x.md"),
            None,
            "вики-артефакт"
        );
        assert_eq!(
            parse_pr_url("https://github.com/a/b/blob/123/x"),
            None,
            "число в пути без pull больше не парсится"
        );
        assert_eq!(
            parse_pr_url("https://git.saas.example/a/b/pulls/9"),
            None,
            "чужой вендор"
        );
        assert_eq!(
            parse_pr_url("https://github.com/a/b/pull/293/files"),
            None,
            "хвост за номером — не canonical"
        );
    }
}
