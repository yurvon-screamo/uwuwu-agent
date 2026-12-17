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

#[derive(Clone)]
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

/// Класс HTTP-статуса автомерж-пробы (#2466, граница владельца —
/// вариант 1): 404 — проба состоялась и PR не найден (definitive-вердикт
/// о PR); прочие не-2xx — проба не узнала состояние PR
/// (инфраструктурный отказ: 401/403/429/5xx и прочие).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProbeStatusClass {
    Success,
    NotFound,
    Transient,
}

/// Чистая классификация статуса пробы (ADR-110: пин без HTTP).
fn classify_probe_status(status: reqwest::StatusCode) -> ProbeStatusClass {
    if status.is_success() {
        ProbeStatusClass::Success
    } else if status.as_u16() == 404 {
        ProbeStatusClass::NotFound
    } else {
        ProbeStatusClass::Transient
    }
}

/// Диспозиция HTTP-статуса пробы после отображения в ошибку (#2466).
#[derive(Debug, Clone, PartialEq, Eq)]
enum ProbeOutcome {
    /// Статус успешный — тело ответа в работу.
    Proceed,
    /// 404 пробы по URL: PR не найден, вызывающий уходит в веточную пробу.
    Missing,
    /// Отказ пробы: класс ошибки уже решён отображением ниже.
    Failed(UsecaseError),
}

/// Чистое отображение статуса пробы в ошибку — единая точка для
/// `probe_pull` и `probe_by_branch` (тест-ревью #2466: точный путь
/// инстанса #2391 — HTTP 401 при PR-ячейке с URL — запинен здесь
/// мутационно; смена класса в этой функции краснит пин в prgate_tests,
/// а не уходит молча в bounce-цикл). `context` — префикс сообщения
/// («probe pulls/{n}» / «probe by branch {branch}»);
/// `not_found_definitive` — 404 является definitive-вердиктом
/// (веточная проба: Pr) либо отсутствием PR с фолбэком (probe_pull:
/// Missing). Прочие не-2xx не-404 — PrTransient по границе варианта 1.
fn probe_outcome(
    status: reqwest::StatusCode,
    context: &str,
    not_found_definitive: bool,
) -> ProbeOutcome {
    match classify_probe_status(status) {
        ProbeStatusClass::Success => ProbeOutcome::Proceed,
        ProbeStatusClass::NotFound if not_found_definitive => {
            ProbeOutcome::Failed(UsecaseError::Pr(format!("{context}: HTTP {status}")))
        }
        ProbeStatusClass::NotFound => ProbeOutcome::Missing,
        ProbeStatusClass::Transient => ProbeOutcome::Failed(UsecaseError::PrTransient(format!(
            "{context}: HTTP {status}"
        ))),
    }
}

/// Чистая классификация отказа merge-API (#2631): HTTP 405 с сообщением
/// «Merge already in progress» в теле — гонка уже идущего мержа,
/// типизированный класс `PrMergeInProgress` (диспозицию решает перепроба
/// в usecase); прочие отказы — прежний `Pr` с прежним форматом текста
/// байт-в-байт. Один лишь статус 405 классом не является: прочие 405
/// обязаны bounce-иться, иначе настоящий отказ при живом Open зависнет
/// в Review. Сообщение читается из поля `message` JSON-тела; при его
/// отсутствии (включая не-JSON тело) — поиск по сырому телу (fallback
/// как у classify_merge в gitea.rs).
fn merge_failure(status: reqwest::StatusCode, number: u64, body: &str) -> UsecaseError {
    let detail: String = body.chars().take(120).collect();
    let message = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["message"].as_str().map(str::to_string));
    let in_progress = message
        .as_deref()
        .unwrap_or(body)
        .contains("Merge already in progress");
    let text = format!("merge #{number}: HTTP {status}: {detail}");
    if status.as_u16() == 405 && in_progress {
        UsecaseError::PrMergeInProgress(text)
    } else {
        UsecaseError::Pr(text)
    }
}

/// Статусы GET-запросов `base_fresh`, при которых проба целиком
/// инфраструктурно отказала (#2466, граница варианта 1): 401/403/429/5xx
/// пробрасываются как PrTransient; прочие не-success (404 и подобные)
/// остаются fail-closed `false` как сегодня — свежесть не доказана.
fn base_fresh_is_transient(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 401 | 403 | 429 | 500..=599)
}

/// GraphQL node id PR лежит в `node_id`, а не в числовом `id`
/// (проверено на живом `GET /pulls/{n}`: `id` — число, `node_id` — строка).
/// SHA головы PR-ветки из тела ответа PR (#2526): гейт повторного
/// тестирования сверяет его с HEAD на момент fail. Чистая функция
/// без HTTP (ADR-110); пустой/отсутствующий sha — None (гейт инертен).
fn pr_head_sha(pr: &Value) -> Option<String> {
    pr["head"]["sha"]
        .as_str()
        .filter(|sha| !sha.is_empty())
        .map(str::to_string)
}

/// Ветка головы PR из тела (#2613): демон различает по ней собственный
/// закрытый PR строки от целевого. Пустой/отсутствующий ref — None.
fn pr_head_ref(pr: &Value) -> Option<String> {
    pr["head"]["ref"]
        .as_str()
        .filter(|r| !r.is_empty())
        .map(str::to_string)
}

/// Ранние вердикты тела PR вместе с HEAD (#2526, пин проводки среза 1).
/// Классификатор отдаёт Merged/Closed/Pending (mergeable=null —
/// GitHub ещё считает, #1232) плюс `head.sha` из того же тела;
/// возврат `None` означает «нужен полный путь с CI-вердиктом».
/// HEAD живёт внутри классификатора, а не рядом с возвратами
/// `probe_pull`, — мутация «Pending-ветка без HEAD» краснит пин
/// классификатора.
fn classify_pull_early(pr: &Value) -> Option<(PrState, Option<String>)> {
    let head_sha = pr_head_sha(pr);
    if pr["merged"].as_bool() == Some(true) {
        return Some((PrState::Merged, head_sha));
    }
    if pr["state"].as_str() == Some("closed") {
        return Some((
            PrState::Closed {
                head_ref: pr_head_ref(pr),
            },
            head_sha,
        ));
    }
    // mergeable=null — pending, не ложный конфликт (#1232)
    pr["mergeable"]
        .as_bool()
        .is_none()
        .then_some((PrState::Pending, head_sha))
}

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
/// Для разрешающих состояний (`clean`/`unstable`) поле `base_fresh`
/// отдаётся true независимо от снимка базы: GitHub уже подтвердил
/// текстовый мерж против текущего конца базы, а CI этого сочетания не
/// гонял — гард #2189 ослаблен в этой границе осознанно (#2468, вариант A);
/// компенсация остатка — post-merge CI мастера там, где он есть (ADR-097).
///
/// Терминальные состояния, которые сами не рассосутся, не уходят в
/// молчаливое ожидание: упавший анализ при зелёном required и
/// удерживающем GitHub PR — красный вердикт (bounce потребителя), а
/// `behind` при strict-политике — зелёный с несвежей базой (bounce
/// «обнови ветку» того же потребителя). Явные исключения, остающиеся
/// в ожидании: блок по алерту при успешно завершённом анализе (гейт
/// ruleset выше порога) и прочие правила refs (деплойменты и т.п.) —
/// причина видна в merge-боксе PR, строка ждёт в Review фикса на ветке.
///
/// `ci_verified` (#2725): проводной `ci_green` — только верифицированный,
/// а им зелень считается при прочитанных контекстах (`has_contexts`) и
/// `mergeable=true`; красный вердикт верифицирован при любом mergeable.
/// Зелёный вердикт на конфликтной голове и вердикт по пустому rollup
/// (голова без единого рана) неверифицированы: на проводе это читается
/// как «неизвестно», а не как зелень и не как красный.
fn compose_pr_state(
    mergeable: bool,
    merge_state: &str,
    verdict: Option<bool>,
    has_contexts: bool,
    base_fresh: bool,
    analysis_failed: bool,
) -> PrState {
    // #2725: проводная зелень верифицирована только по прочитанным
    // контекстам; зелёный вердикт на конфликтной голове (mergeable=false)
    // проводной зеленью не является — GitHub такой PR не увержит.
    let verified =
        verdict.is_some() && has_contexts && (mergeable || verdict == Some(false));
    if !mergeable {
        return PrState::Open {
            mergeable: false,
            ci_green: verdict.unwrap_or(false),
            ci_verified: verified,
            base_fresh,
        };
    }
    match verdict {
        Some(false) => PrState::Open {
            mergeable: true,
            ci_green: false,
            ci_verified: verified,
            base_fresh,
        },
        // Текстовый мерж подтверждён GitHub против текущего конца базы —
        // отстающий снимок CI мерж не блокирует (#2468, вариант A)
        Some(true) if merge_state_allows(merge_state) => PrState::Open {
            mergeable: true,
            ci_green: true,
            ci_verified: verified,
            base_fresh: true,
        },
        // GitHub держит PR, а анализ уже упал: ждать нечего — красный.
        Some(true) if analysis_failed && !merge_state_allows(merge_state) => PrState::Open {
            mergeable: true,
            ci_green: false,
            ci_verified: verified,
            base_fresh: true,
        },
        // Strict-база ушла: потребитель скажет «обнови ветку» по свежести.
        Some(true) if merge_state == "behind" => PrState::Open {
            mergeable: true,
            ci_green: true,
            ci_verified: verified,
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

    /// Взведён ли defer-гейт квоты (#2439): Some(()) — пробы закрыты без сети.
    pub(super) fn gate_deferred(&self) -> Option<()> {
        self.gate
            .deferred_state(std::time::Instant::now())
            .map(|_| ())
    }

    /// GET под defer-гейтом для соседних зондов (master_ci, uwuwu#2492).
    pub(super) async fn get_owned(
        &self,
        path: &str,
    ) -> UsecaseResult<(reqwest::StatusCode, Value)> {
        self.get(path).await
    }

    async fn get(&self, path: &str) -> UsecaseResult<(reqwest::StatusCode, Value)> {
        let resp = self
            .http
            .get(format!("https://api.github.com{path}"))
            .bearer_auth(&self.token)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
            .map_err(|e| UsecaseError::PrTransient(format!("transport {path}: {e}")))?;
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
            .map_err(|e| UsecaseError::PrTransient(format!("body {path}: {e}")))?;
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
            .map_err(|e| UsecaseError::PrTransient(format!("graphql transport: {e}")))?;
        let status = resp.status();
        let headers = resp.headers().clone();
        if let Some(fail) = crate::gherr::classify(status, &headers) {
            self.arm_gate(&fail);
        }
        let text = resp
            .text()
            .await
            .map_err(|e| UsecaseError::PrTransient(format!("graphql body: {e}")))?;
        let body = decode_response(status, headers, text, "pr gate graphql")?;
        if !status.is_success() {
            return Err(UsecaseError::PrTransient(format!(
                "pr gate graphql: HTTP {status}"
            )));
        }
        if let Some(fail) = crate::gherr::classify_gql_errors(&body) {
            self.arm_gate(&fail);
            return Err(UsecaseError::PrTransient(format!(
                "pr gate graphql: {fail}"
            )));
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
    ) -> UsecaseResult<(Option<bool>, bool, bool)> {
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
            return Ok((None, false, false));
        };
        Ok((
            classify_required_checks(&nodes),
            analysis_failed(&nodes),
            !nodes.is_empty(),
        ))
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
        // #2466: инфраструктурный статус на GET свежести — проба целиком
        // transient, stale-bounce по отказу инфраструктуры не положен.
        if base_fresh_is_transient(ref_status) {
            return Err(UsecaseError::PrTransient(format!(
                "base_fresh git/ref/heads/{base_ref}: HTTP {ref_status}"
            )));
        }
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
                if base_fresh_is_transient(status) {
                    return Err(UsecaseError::PrTransient(format!(
                        "base_fresh commits/{sha}: HTTP {status}"
                    )));
                }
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
    ) -> UsecaseResult<Option<(PrState, Option<String>)>> {
        let (status, pr) = self
            .get(&format!("/repos/{owner}/{repo}/pulls/{number}"))
            .await?;
        match probe_outcome(status, &format!("probe pulls/{number}"), false) {
            ProbeOutcome::Missing => return Ok(None),
            ProbeOutcome::Failed(e) => return Err(e),
            ProbeOutcome::Proceed => {}
        }
        // Ранние возвраты — только через классификатор (#2526): HEAD
        // едет внутри него, гейт не разоружается в окне после пуша.
        if let Some(early) = classify_pull_early(&pr) {
            return Ok(Some(early));
        }
        // mergeable здесь задан: None ушёл в Pending классификатором.
        let mergeable = pr["mergeable"].as_bool().unwrap_or(false);
        let pr_node_id = pr_node_id(&pr)?;
        // `mergeable_state` — verdict GitHub; required-чеки адаптера дают
        // красный/pending, но зелёный ветки не должен оборачиваться в
        // 405 и bounce, пока GitHub держит PR (gate ещё не отрепорчен,
        // ruleset code_scanning, устаревшая база).
        let state = pr["mergeable_state"].as_str().unwrap_or("unknown");
        let (verdict, failed, has_contexts) =
            self.ci_verdict(owner, repo, number, pr_node_id).await?;
        // Свежесть снимка базы считаем только при «мерж напрашивается»
        // (#2189): конфликт и красный/ожидающий CI закрывают вердикт без GET.
        // При лагe снимка и разрешающем state мерж идёт по текстовому
        // подтверждению GitHub (#2468), снимок нужен лишь для лога.
        let imminent = mergeable && verdict == Some(true) && merge_state_allows(state);
        let base_fresh = if imminent {
            self.base_fresh(owner, repo, &pr).await?
        } else {
            true
        };
        if imminent && !base_fresh {
            tracing::info!(
                event = "prgate.snapshot_lag_allowed",
                repo = %format!("{owner}/{repo}"),
                pr = number,
                "Снимок базы отстаёт от текущего конца ветки, но GitHub разрешает мерж — мержить по текстовому мержу (#2468)"
            );
        }
        Ok(Some((
            compose_pr_state(mergeable, state, verdict, has_contexts, base_fresh, failed),
            pr_head_sha(&pr),
        )))
    }

    async fn probe_by_branch(
        &self,
        repo: &str,
        branch: &str,
    ) -> UsecaseResult<Option<(u64, PrState, Option<String>)>> {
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
        match probe_outcome(status, &format!("probe by branch {branch}"), true) {
            ProbeOutcome::Failed(e) => return Err(e),
            ProbeOutcome::Proceed => {}
            // 404 веточной пробы — definitive Pr внутри probe_outcome:
            // Missing здесь недостижимо по построению отображения.
            ProbeOutcome::Missing => unreachable!("404 веточной пробы definitive"),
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
            Some(n) => Ok(self
                .probe_pull(owner, name, n)
                .await?
                .map(|(s, head_sha)| (n, s, head_sha))),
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
                if let Some((state, head_sha)) = self.probe_pull(&owner, &repo, number).await? {
                    return Ok(PrProbe {
                        state,
                        url: Some(url.to_string()),
                        head_sha,
                    });
                }
            }
        }
        if let Some(branch) = branch.filter(|b| !b.is_empty()) {
            if let Some((number, state, head_sha)) =
                self.probe_by_branch(project_repo, branch).await?
            {
                return Ok(PrProbe {
                    state,
                    url: Some(format!("https://github.com/{project_repo}/pull/{number}")),
                    head_sha,
                });
            }
        }
        Ok(PrProbe {
            state: PrState::Missing,
            url: None,
            head_sha: None,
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
            return Err(merge_failure(status, number, &text));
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
                head_sha: None,
            });
        }
        match self.probe_inner(project_repo, pr_url, branch).await {
            Ok(probe) => Ok(probe),
            Err(e) => match self.gate.deferred_state(std::time::Instant::now()) {
                Some(state) => Ok(PrProbe {
                    state,
                    url: cell_url,
                    head_sha: None,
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
