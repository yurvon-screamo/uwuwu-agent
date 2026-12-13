//! PR-шлюз проекта: GitHub REST (пробы/мерж) — реализация PrGateway.

use super::http_timeout;
use super::prgate_checks::{
    analysis_failed, classify_required_checks, decode_response, graphql_contexts,
    REQUIRED_CHECKS_QUERY,
};
use async_trait::async_trait;
use serde_json::{json, Value};
use uwuwu_usecase::{PrGateway, PrProbe, PrState};
use uwuwu_usecase::{UsecaseError, UsecaseResult};

pub struct GhPrGateway {
    token: String,
    http: reqwest::Client,
    /// Общий defer-гейт квоты аккаунта (#2439): взводится по
    /// Core/Secondary в `get`/`graphql`, замыкает `probe` в Deferred.
    gate: std::sync::Arc<crate::gherr::RestDeferGate>,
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
/// `mergeable_state` GitHub, вердикт required-чеков, свежесть базы
/// (#2189) и терминальный провал анализа. Конфликт остаётся открытым
/// PR — его bounce делает потребитель по `mergeable: false`.
///
/// Терминальные состояния, которые сами не рассосутся, не уходят в
/// молчаливое ожидание: упавший анализ при зелёном required и
/// удерживающем GitHub PR — красный вердикт (bounce потребителя), а
/// `behind` при strict-политике — зелёный с несвежей базой (bounce
/// «обнови ветку» того же потребителя). Явные исключения, остающиеся
/// в ожидании: блок по алерту при успешно завершённом анализе (гейт
/// ruleset выше порога) и прочие правила refs (деплойменты и т.п.) —
/// причина видна в merge-боксе PR, строка ждёт в Review фикса на ветке.
fn compose_pr_state(
    mergeable: bool,
    merge_state: &str,
    verdict: Option<bool>,
    base_fresh: bool,
    analysis_failed: bool,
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
        // GitHub держит PR, а анализ уже упал: ждать нечего — красный.
        Some(true) if analysis_failed && !merge_state_allows(merge_state) => PrState::Open {
            mergeable: true,
            ci_green: false,
            base_fresh: true,
        },
        // Strict-база ушла: потребитель скажет «обнови ветку» по свежести.
        Some(true) if merge_state == "behind" => PrState::Open {
            mergeable: true,
            ci_green: true,
            base_fresh: false,
        },
        _ => PrState::Pending,
    }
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
        Self::with_gate(
            token,
            std::sync::Arc::new(crate::gherr::RestDeferGate::new()),
        )
    }

    pub fn with_gate(token: String, gate: std::sync::Arc<crate::gherr::RestDeferGate>) -> Self {
        Self {
            token,
            http: reqwest::Client::builder()
                .user_agent(concat!("uwuwu-server/", env!("CARGO_PKG_VERSION")))
                .timeout(http_timeout())
                .build()
                .expect("reqwest client"),
            gate,
        }
    }

    /// Взведение гейта из рантайм-backoff (`[github] gql_backoff_secs`,
    /// #2439): Permission молчит внутри `arm`.
    fn arm_gate(&self, fail: &crate::gherr::GhFail) {
        let backoff =
            std::time::Duration::from_secs(uwuwu_usecase::runtime_values::gql_backoff_secs());
        self.gate.arm_with_warn(fail, backoff);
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
        // Точка взведения гейта (#2439): классификация заголовков до
        // декодера; дальше прежний путь ошибки через decode_response.
        if let Some(fail) = crate::gherr::classify(status, &headers) {
            self.arm_gate(&fail);
        }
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
        if let Some(fail) = crate::gherr::classify(status, &headers) {
            self.arm_gate(&fail);
        }
        let text = resp
            .text()
            .await
            .map_err(|e| UsecaseError::Pr(format!("graphql body: {e}")))?;
        let body = decode_response(status, headers, text, "pr gate graphql")?;
        if !status.is_success() {
            return Err(UsecaseError::Pr(format!("pr gate graphql: HTTP {status}")));
        }
        if let Some(fail) = crate::gherr::classify_gql_errors(&body) {
            self.arm_gate(&fail);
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
    ) -> UsecaseResult<(Option<bool>, bool)> {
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
            return Ok((None, false));
        };
        Ok((classify_required_checks(&nodes), analysis_failed(&nodes)))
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
        let (verdict, failed) = self.ci_verdict(owner, repo, number, pr_node_id).await?;
        // Свежесть базы проверяем только при «мерж напрашивается»
        // (#2189): конфликт и красный/ожидающий CI закрывают вердикт без GET.
        let imminent = mergeable && verdict == Some(true) && merge_state_allows(state);
        let base_fresh = if imminent {
            self.base_fresh(owner, repo, &pr).await?
        } else {
            true
        };
        Ok(Some(compose_pr_state(
            mergeable, state, verdict, base_fresh, failed,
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

impl GhPrGateway {
    /// Внутренняя проба без defer-гейта: прежнее тело `probe` (#2439).
    async fn probe_inner(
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

    async fn merge_inner(&self, project_repo: &str, pr_url: &str) -> UsecaseResult<()> {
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

#[async_trait]
impl PrGateway for GhPrGateway {
    /// Проба с defer-гейтом (#2439): взведённый гейт замыкает вход без
    /// сети; Err при взведённом на момент возврата гейте превращается
    /// в тот же `Deferred`. Гонка «Permission vs конкурентный arm»
    /// принята осознанно: один тик ждёт вместо bounce, после reset
    /// Permission выходит наружу.
    async fn probe(
        &self,
        project_repo: &str,
        pr_url: Option<&str>,
        branch: Option<&str>,
    ) -> UsecaseResult<PrProbe> {
        let cell_url = pr_url.filter(|u| !u.is_empty()).map(str::to_string);
        if let Some(state) = self.gate.deferred_state(std::time::Instant::now()) {
            return Ok(PrProbe {
                state,
                url: cell_url,
            });
        }
        match self.probe_inner(project_repo, pr_url, branch).await {
            Ok(probe) => Ok(probe),
            Err(e) => match self.gate.deferred_state(std::time::Instant::now()) {
                Some(state) => Ok(PrProbe {
                    state,
                    url: cell_url,
                }),
                None => Err(e),
            },
        }
    }

    async fn merge(&self, project_repo: &str, pr_url: &str) -> UsecaseResult<()> {
        self.merge_inner(project_repo, pr_url).await
    }
}

#[cfg(test)]
#[path = "prgate_tests.rs"]
mod tests;
