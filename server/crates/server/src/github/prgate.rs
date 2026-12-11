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
/// Не-required чеки (CodeQL, Analyze) в вердикт не входят: финальное
/// разрешение мержа адаптер берёт у GitHub из `mergeable_state` PR,
/// а не из собственной догадки о правилах репозитория (origa#2052).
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

/// GraphQL node id PR лежит в `node_id`, а не в числовом `id`
/// (проверено на живом `GET /pulls/{n}`: `id` — число, `node_id` — строка).
fn pr_node_id(pr: &Value) -> UsecaseResult<&str> {
    pr["node_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| UsecaseError::Pr("probe pulls: нет node_id PR".into()))
}

/// `mergeable_state` — собственный вердикт GitHub о готовности PR к мержу
/// (с учётом ruleset и code quality). `unstable` означает, что required
/// satisfied, а красные чеки не-required — мерж разрешён. Остальные
/// состояния (`blocked`, `behind`, `dirty`, `unknown`) — не зелёный:
/// адаптер ждёт следующий тик, а не получает 405 от merge API.
fn merge_state_allows(state: &str) -> bool {
    matches!(state, "clean" | "unstable")
}

/// Чистая композиция ответа адаптера: `mergeable` из REST,
/// `mergeable_state` GitHub, вердикт required-чеков и свежесть базы
/// (#2189). Конфликт остаётся открытым PR — его bounce делает
/// потребитель по `mergeable: false`; `blocked` при зелёных required —
/// ожидание, не зелёный и не bounce.
fn compose_pr_state(
    mergeable: bool,
    merge_state: &str,
    verdict: Option<bool>,
    base_fresh: bool,
) -> PrState {
    if !mergeable {
        return PrState::Open {
            mergeable: false,
            ci_green: verdict.unwrap_or(false),
            base_fresh,
        };
    }
    match verdict {
        Some(false) => PrState::Open {
            mergeable: true,
            ci_green: false,
            base_fresh,
        },
        Some(true) if merge_state_allows(merge_state) => PrState::Open {
            mergeable: true,
            ci_green: true,
            base_fresh,
        },
        _ => PrState::Pending,
    }
}

/// Разбор тела GraphQL: не-JSON/нет `data` — ошибка, а не зелёный;
/// `hasNextPage` — неполный вердикт (None = pending).
fn graphql_contexts(body: &Value) -> UsecaseResult<Option<Vec<Value>>> {
    let data = body.get("data").filter(|d| d.is_object());
    let pr = data
        .and_then(|d| d.get("repository"))
        .and_then(|r| r.get("pullRequest"))
        .filter(|p| p.is_object());
    let Some(pr) = pr else {
        return Err(UsecaseError::Pr("pr gate graphql: нет PR в data".into()));
    };
    // Нет rollup/contexts — чеки ещё не зарепорчены: пустой набор, а не
    // ошибка и не зелёный вердикт сам по себе — финальное решение
    // принимает mergeable_state.
    let Some(contexts) = pr
        .get("statusCheckRollup")
        .and_then(|s| s.get("contexts"))
        .filter(|c| c.is_object())
    else {
        return Ok(Some(Vec::new()));
    };
    if contexts["pageInfo"]["hasNextPage"].as_bool() == Some(true) {
        return Ok(None);
    }
    Ok(Some(
        contexts["nodes"].as_array().cloned().unwrap_or_default(),
    ))
}

/// Общий разбор ответа GitHub: классификация 403/429 — громкая ошибка
/// с адресом вызова; пустое/не-JSON тело — Null (легально для REST,
/// GraphQL-ветка требует JSON и падает отдельно в `graphql`).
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

/// Свежесть базы (#2189): зелёный чек — снимок merge-рефа на момент рана.
/// Доказательство свежести — первый родитель test-мержа `merge_commit_sha`,
/// совпадающий с текущим концом базовой ветки. При `null` доступен только
/// `base.sha`: это снимок на момент последнего расчёта мержабельности, а не
/// живой конец ветки (ревью #2189, origa PR 1098/1064), поэтому фолбэк
/// консервативен и почти всегда даёт false — fail-closed, не доказательство.
/// Недочитанный снимок/конец — тоже false: сочетание головы с текущей
/// базой без проверки не мержим. Чистая функция без HTTP (ADR-110):
/// вендорная проба остаётся в адаптере.
fn classify_base_fresh(pr: &Value, merge_parent: Option<&str>, current_tip: Option<&str>) -> bool {
    let Some(tip) = current_tip else {
        return false;
    };
    if pr["merge_commit_sha"].as_str().is_some() {
        // test-мерж собран: его первый родитель — база на момент сборки
        // merge-рефа; падение чтения родителя здесь уже false
        return merge_parent == Some(tip);
    }
    match pr["base"]["sha"].as_str() {
        Some(base) => base == tip,
        None => false,
    }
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
        if !body.is_object() || body.get("data").is_none() {
            return Err(UsecaseError::Pr("pr gate graphql: не-JSON ответ".into()));
        }
        Ok(body)
    }

    /// CI-вердикт по required-чекам PR: Some(true) — зелёный,
    /// Some(false) — красный, None — required ещё в работе (pending).
    /// Не-required чеки в вердикт не входят; разрешение мержа адаптер
    /// берёт из `mergeable_state`, а не из догадок о правилах репозитория.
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
        let Some(nodes) = graphql_contexts(&body)? else {
            // больше страницы чеков — вердикт неполный, лучше pending
            return Ok(None);
        };
        Ok(classify_required_checks(&nodes))
    }

    /// Свежесть базы по снимку рана против текущего конца ветки (#2189):
    /// первый родитель `merge_commit_sha`, при null — консервативный
    /// фолбэк на `base.sha` (снимок мержабельности, не доказательство);
    /// конец ветки — `git/ref/heads/{base}`. Два дополнительных GET только
    /// когда мерж уже напрашивается (mergeable и CI зелёные). Ошибки
    /// транспорта — Err, как у остальных проб; недочитанный JSON/404 —
    /// false (fail-closed).
    async fn base_fresh(&self, owner: &str, repo: &str, pr: &Value) -> UsecaseResult<bool> {
        let Some(base_ref) = pr["base"]["ref"].as_str() else {
            return Ok(false);
        };
        let (ref_status, ref_body) = self
            .get(&format!("/repos/{owner}/{repo}/git/ref/heads/{base_ref}"))
            .await?;
        let current_tip = if ref_status.is_success() {
            ref_body["object"]["sha"].as_str()
        } else {
            None
        };
        let merge_parent = match pr["merge_commit_sha"].as_str() {
            Some(sha) => {
                let (status, commit) = self
                    .get(&format!("/repos/{owner}/{repo}/commits/{sha}"))
                    .await?;
                if status.is_success() {
                    commit["parents"][0]["sha"].as_str().map(str::to_string)
                } else {
                    None
                }
            }
            None => None,
        };
        Ok(classify_base_fresh(
            pr,
            merge_parent.as_deref(),
            current_tip,
        ))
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
        let pr_node_id = pr_node_id(&pr)?;
        // `mergeable_state` — verdict GitHub; required-чеки адаптера дают
        // красный/pending, но зелёный ветки не должен оборачиваться в
        // 405 и bounce, пока GitHub держит PR (gate ещё не отрепорчен,
        // ruleset code_scanning, устаревшая база).
        let state = pr["mergeable_state"].as_str().unwrap_or("unknown");
        let verdict = self.ci_verdict(owner, repo, number, pr_node_id).await?;
        // Свежесть базы проверяем только при «мерж напрашивается»
        // (#2189): конфликт и красный/ожидающий CI закрывают вердикт без GET.
        let imminent = mergeable && verdict == Some(true) && merge_state_allows(state);
        let base_fresh = if imminent {
            self.base_fresh(owner, repo, &pr).await?
        } else {
            true
        };
        Ok(Some(compose_pr_state(
            mergeable, state, verdict, base_fresh,
        )))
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
    fn base_fresh_when_test_merge_parent_is_current_tip() {
        // merge_commit_sha — test-мерж: его первый родитель — база на момент
        // сборки merge-рефа; совпадает с концом ветки — сочетание проверено
        let pr = json!({ "merge_commit_sha": "test-merge", "base": { "sha": "old-base" } });
        assert!(classify_base_fresh(&pr, Some("base-now"), Some("base-now")));
    }

    #[test]
    fn base_stale_when_test_merge_parent_lags_current_tip() {
        // #2189: инцидент origa#1067 — master ушёл после рана, текстового
        // конфликта нет; первый родитель позади конца ветки — не мержим
        let pr = json!({ "merge_commit_sha": "test-merge", "base": { "sha": "old-base" } });
        assert!(!classify_base_fresh(
            &pr,
            Some("base-at-run"),
            Some("base-now")
        ));
    }

    #[test]
    fn base_fallback_is_snapshot_not_freshness_proof() {
        // Ревью #2189: при merge_commit_sha=null base.sha — снимок на момент
        // последнего расчёта мержабельности, не живой конец ветки. Пиним
        // поведение честно: расхождение — false (fail-closed), совпадение
        // допускается как консервативный фолбэк, а не доказательство свежести
        let pr = json!({ "merge_commit_sha": null, "base": { "sha": "base-now" } });
        assert!(classify_base_fresh(&pr, None, Some("base-now")));
        let stale = json!({ "merge_commit_sha": null, "base": { "sha": "base-at-open" } });
        assert!(!classify_base_fresh(&stale, None, Some("base-now")));
    }

    #[test]
    fn base_fresh_fail_closed_on_missing_data() {
        // Недочитанный родитель/конец ветки — свежесть не доказана; при
        // наличии test-мержа не подменяем его устаревшим base.sha
        let pr = json!({ "merge_commit_sha": "test-merge", "base": { "sha": "base-now" } });
        assert!(!classify_base_fresh(&pr, None, Some("base-now")));
        assert!(!classify_base_fresh(&pr, Some("base-now"), None));
        let empty = json!({});
        assert!(!classify_base_fresh(&empty, None, Some("base-now")));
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

    #[test]
    fn reads_graphql_node_id_from_rest_pull_body() {
        // Живой ответ GET /pulls/{n}: `id` — число базы, `node_id` — строка
        let pr = json!({
            "id": 5724744167_u64,
            "node_id": "PR_kwDOP7B5Xc8AAAABVTip5w"
        });
        assert_eq!(
            pr_node_id(&pr).expect("node_id из REST"),
            "PR_kwDOP7B5Xc8AAAABVTip5w"
        );
        assert!(pr_node_id(&json!({ "id": 5724744167_u64 })).is_err());
    }

    #[test]
    fn merge_state_allows_only_github_mergeable_states() {
        assert!(merge_state_allows("clean"));
        assert!(merge_state_allows("unstable"));
        for state in ["blocked", "behind", "dirty", "unknown", ""] {
            assert!(!merge_state_allows(state), "state={state}");
        }
    }

    #[test]
    fn compose_pr_state_keeps_conflict_bounce_and_waits_on_blocked() {
        // Таблица состояний: конфликт — открытый PR (bounce потребителя),
        // красный required — красный, blocked/unknown — ожидание.
        let open = |mergeable, ci_green| PrState::Open {
            mergeable,
            ci_green,
            base_fresh: true,
        };
        let cases = [
            (false, "dirty", Some(true), true, open(false, true)),
            (false, "dirty", None, true, open(false, false)),
            (false, "dirty", Some(false), true, open(false, false)),
            (true, "clean", Some(true), true, open(true, true)),
            (
                true,
                "clean",
                Some(true),
                false,
                PrState::Open {
                    mergeable: true,
                    ci_green: true,
                    base_fresh: false,
                },
            ),
            (true, "unstable", Some(true), true, open(true, true)),
            (true, "clean", Some(false), true, open(true, false)),
            (true, "blocked", Some(true), true, PrState::Pending),
            (true, "blocked", None, true, PrState::Pending),
            (true, "blocked", Some(false), true, open(true, false)),
            (true, "behind", Some(true), true, PrState::Pending),
            (true, "unknown", Some(true), true, PrState::Pending),
        ];
        for (mergeable, state, verdict, base_fresh, expected) in cases {
            assert_eq!(
                compose_pr_state(mergeable, state, verdict, base_fresh),
                expected,
                "mergeable={mergeable} state={state} verdict={verdict:?} base_fresh={base_fresh}"
            );
        }
    }

    #[test]
    fn graphql_contexts_rejects_missing_data_and_incomplete_pages() {
        assert!(graphql_contexts(&Value::Null).is_err());
        assert!(graphql_contexts(&json!({ "errors": [{ "message": "boom" }] })).is_err());
        assert!(graphql_contexts(&json!({ "data": {} })).is_err());
        let no_rollup = json!({ "data": { "repository": { "pullRequest": {
            "statusCheckRollup": null
        } } } });
        assert_eq!(
            graphql_contexts(&no_rollup).expect("read"),
            Some(Vec::new())
        );
        let incomplete = json!({
            "data": { "repository": { "pullRequest": { "statusCheckRollup": {
                "contexts": { "pageInfo": { "hasNextPage": true }, "nodes": [] }
            } } } }
        });
        assert_eq!(graphql_contexts(&incomplete).expect("read"), None);
        let complete = json!({
            "data": { "repository": { "pullRequest": { "statusCheckRollup": {
                "contexts": { "pageInfo": { "hasNextPage": false }, "nodes": [
                    { "__typename": "CheckRun", "isRequired": true, "status": "COMPLETED", "conclusion": "SUCCESS" }
                ] }
            } } } }
        });
        assert_eq!(
            graphql_contexts(&complete).expect("read").map(|n| n.len()),
            Some(1)
        );
    }

    #[tokio::test]
    #[ignore = "живой read-only прогон: GH_TOKEN + api.github.com; REST pulls → GraphQL required"]
    async fn live_probe_reads_open_pr_through_the_adapter() {
        let token = std::env::var("GH_TOKEN").expect("GH_TOKEN для живого прогона");
        let gateway = GhPrGateway::new(token);
        let probe_url = |name: &str| {
            std::env::var(name)
                .unwrap_or_else(|_| panic!("{name}=https://github.com/<owner>/<repo>/pull/<N>"))
        };
        let green = probe_url("UWUWU_PR_GREEN");
        let probe = gateway
            .probe("yurvon-screamo/origa", Some(&green), None)
            .await
            .expect("probe на открытом PR");
        // base_fresh не пиним: он зависит от движения master после рана PR,
        // точную таблицу даёт compose_pr_state_keeps_conflict_bounce_and_waits_on_blocked
        assert!(
            matches!(
                probe.state,
                PrState::Open {
                    mergeable: true,
                    ci_green: true,
                    ..
                }
            ),
            "URL: {green} → {:?}",
            probe.state
        );

        // gate ещё не отрепорчен: GitHub держит PR (blocked), зелёного быть не должно
        let pending_url = probe_url("UWUWU_PR_PENDING");
        let pending = gateway
            .probe("yurvon-screamo/origa", Some(&pending_url), None)
            .await
            .expect("probe с ожидающим gate");
        assert_eq!(pending.state, PrState::Pending, "URL: {pending_url}");

        // красный required-чек остаётся красным (bounce по CI)
        let red_url = probe_url("UWUWU_PR_RED");
        let red = gateway
            .probe("yurvon-screamo/origa", Some(&red_url), None)
            .await
            .expect("probe с красным gate");
        assert_eq!(
            red.state,
            PrState::Open {
                mergeable: true,
                ci_green: false,
                base_fresh: true,
            },
            "URL: {red_url}"
        );
        // конфликт — открытый PR с mergeable: false, bounce делает потребитель
        let conflict = probe_url("UWUWU_PR_CONFLICT");
        let probe = gateway
            .probe("yurvon-screamo/origa", Some(&conflict), None)
            .await
            .expect("probe конфликтного PR");
        assert!(
            matches!(
                probe.state,
                PrState::Open {
                    mergeable: false,
                    ..
                }
            ),
            "конфликт не должен становиться Pending: {conflict} → {:?}",
            probe.state
        );
    }
}
