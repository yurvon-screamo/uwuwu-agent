//! Gitea PR-шлюз: REST /api/v1 (пробы/мерж) — реализация PrGateway (#1269).
//! Проба и мерж — точечно по PR-URL (ячейка — источник истины, ADR-021);
//! веточной пробы у шлюза нет (fm-ветка вторична, project_repo — репо
//! доски в hub, не репо кода задачи). Тесты — gitea_tests.rs.

use crate::github::http_timeout;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::collections::HashMap;
use uwuwu_usecase::{PrGateway, PrProbe, PrState, UsecaseError, UsecaseResult};

/// host/owner/repo/number из URL PR Gitea-семейства:
/// `<scheme>://<host>/{owner}/{repo}/pulls/{number}`. Строгая форма:
/// 4 сегмента пути, третий — `pulls`, хвост — число; трейлинг `/`
/// допустим; чужие сущности (issues/files) и мусор — None.
pub(crate) fn parse_gitea_pr_url(url: &str) -> Option<(String, String, String, u64)> {
    let rest = url.trim().split_once("://")?.1;
    let (host, path) = rest.trim_end_matches('/').split_once('/')?;
    if host.is_empty() {
        return None;
    }
    let mut parts = path.split('/');
    let owner = parts.next()?.to_string();
    let repo = parts.next()?.to_string();
    if parts.next()? != "pulls" {
        return None;
    }
    let number = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((host.to_string(), owner, repo, number))
}

/// Тело GET /repos/{o}/{r}/pulls/{n} → вердикт. ci_green=true без
/// ci_verified — не «зелёный CI» (#2619), а решение 3 владельца
/// (#1848): required-чеки держит сам форж — branch protection плюс
/// нативный авто-мерж; фабрика CI не читает и не ждёт (поллинг
/// запрещён). Проводной вердикт pr_status читает только
/// верифицированный зелёный (ci_verified); прочитанный combined
/// status головы уточняет вердикт в probe (refine_ci). merged →
/// Merged; closed → Closed; mergeable отсутствует или null (инстанс
/// ещё считает) → Pending — симметрия GitHub #1232.
/// SHA головы PR-ветки из тела ответа (#2526): чистый классификатор
/// рядом с `classify_pr`; пустой/отсутствующий sha — None.
pub(crate) fn pr_head_sha(body: &Value) -> Option<String> {
    body["head"]["sha"]
        .as_str()
        .filter(|sha| !sha.is_empty())
        .map(str::to_string)
}

/// Ветка головы PR из тела (#2613): демон различает по ней собственный
/// закрытый PR строки от целевого. Пустой/отсутствующий ref — None.
pub(crate) fn pr_head_ref(body: &Value) -> Option<String> {
    body["head"]["ref"]
        .as_str()
        .filter(|r| !r.is_empty())
        .map(str::to_string)
}

/// Полная проводка успешной пробы тела PR (#2526): вердикт и HEAD
/// одним классификатором — единственная точка, которую зовёт probe.
pub(crate) fn pr_probe_parts(body: &Value) -> (PrState, Option<String>) {
    (classify_pr(body), pr_head_sha(body))
}

pub(crate) fn classify_pr(body: &Value) -> PrState {
    if body["merged"].as_bool() == Some(true) {
        return PrState::Merged;
    }
    if body["state"].as_str() == Some("closed") {
        return PrState::Closed {
            head_ref: pr_head_ref(body),
        };
    }
    let Some(mergeable) = body["mergeable"].as_bool() else {
        return PrState::Pending;
    };
    PrState::Open {
        mergeable,
        ci_green: true,
        ci_verified: false,
        // Конвенция ADR-112: вендорная проба свежести живёт в адаптере;
        // у Gitea её нет, true — НЕ доказательство. Required-чеки держит
        // форж (#1848), а актуальность базы branch protection гарантирует
        // лишь при block_on_outdated_branch. Факт для git.l4a.ru не
        // подтверждён: токен из GITEA_TOKENS без admin-прав. Хост
        // git.true-wash.com в GITEA_TOKENS с 20.12.2026 (uwuwu#2771),
        // живая проба pr_status — state=open; остаток класса #2189 записан в тело задачи
        base_fresh: true,
    }
}

/// Вердикт combined status головы PR (#2619): читается из
/// GET /repos/{o}/{r}/commits/{sha}/status. Живая форма элемента
/// statuses[] — ключ `status` (swagger Gitea CommitStatus.status;
/// `state` — только агрегат верхнего уровня CombinedStatus; ревью
/// #2619: чтение элемента по `state` делало Green/Red недостижимыми).
/// Семантика all-statuses: required-подмножества combined status не
/// отдаёт (branch protection требует admin-токена), поэтому любой
/// failure/error — Red, а не только гейтящий статус как у GitHub.
/// Unknown — статусов нет или тело не читается: прежняя конвенция
/// ADR-112 (форж держит required сам). Неизвестная строка состояния
/// или элемент без ключа `status` — fail-closed в PendingChecks:
/// зелёным чужой вокбуляр не называем.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CombinedCi {
    Green,
    Red,
    PendingChecks,
    Unknown,
}

pub(crate) fn classify_combined_status(body: &Value) -> CombinedCi {
    let Some(statuses) = body["statuses"].as_array() else {
        return CombinedCi::Unknown;
    };
    if statuses.is_empty() {
        return CombinedCi::Unknown;
    }
    let mut pending = false;
    for status in statuses {
        match status["status"]
            .as_str()
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("success") | Some("warning") | Some("skipped") | Some("neutral") => {}
            Some("failure") | Some("error") => return CombinedCi::Red,
            _ => pending = true,
        }
    }
    if pending {
        CombinedCi::PendingChecks
    } else {
        CombinedCi::Green
    }
}

/// Путь combined status головы PR как данные (пин формы вызова —
/// аналог merge_request_parts).
pub(crate) fn combined_status_path(owner: &str, repo: &str, sha: &str) -> String {
    format!("/repos/{owner}/{repo}/commits/{sha}/status")
}

/// Уточнение Open-вердикта прочитанным combined status (#2619):
/// Green/Red помечают вердикт верифицированным (Red — all-statuses,
/// см. classify_combined_status), PendingChecks уводит пробу в
/// Pending (pending — не bounce), Unknown оставляет конвенцию
/// ADR-112. Конфликт (mergeable=false) не трогаем — bounce
/// «PR conflicts» приоритетнее ожидания чеков; не-Open вердикты
/// проходят как есть.
pub(crate) fn refine_ci(state: PrState, verdict: CombinedCi) -> PrState {
    let PrState::Open {
        mergeable: true,
        base_fresh,
        ..
    } = state
    else {
        return state;
    };
    match verdict {
        CombinedCi::Green => PrState::Open {
            mergeable: true,
            ci_green: true,
            ci_verified: true,
            base_fresh,
        },
        CombinedCi::Red => PrState::Open {
            mergeable: true,
            ci_green: false,
            ci_verified: true,
            base_fresh,
        },
        CombinedCi::PendingChecks => PrState::Pending,
        CombinedCi::Unknown => state,
    }
}

/// Тело POST /repos/{o}/{r}/pulls/{n}/merge (#1848): нативный авто-мерж
/// Gitea вместо немедленного мерджа — форж сам держит PR до зелёных
/// required-чеков (поллинг-машинерия в фабрике запрещена владельцем).
/// Расписание ставится и при красных/висящих чеках (Gitea
/// MergeCheckTypeAuto пропускает not-ready), а резолвится сразу, когда
/// required-чеков ещё нет (branch protection не применён) — поведение
/// до срезов #1848 не меняется.
pub(crate) fn merge_body() -> Value {
    json!({ "Do": "merge", "merge_when_checks_succeed": true })
}

/// Глагол и URL вызова мержа как данные — единственный пин глагола:
/// у Gitea на /merge зарегистрированы GET/POST/DELETE (m.Combo в
/// routers/api/v1/api.go), PUT отвечает ПУСТЫМ 405, и классификатором
/// такой отказ не отличим от легального — возврат к PUT тестами
/// classify_merge не ловится (#1848, Common-пин ревью).
pub(crate) fn merge_request_parts(
    host: &str,
    owner: &str,
    repo: &str,
    number: u64,
) -> (reqwest::Method, String) {
    (
        reqwest::Method::POST,
        format!("https://{host}/api/v1/repos/{owner}/{repo}/pulls/{number}/merge"),
    )
}

/// Ответ POST /repos/{o}/{r}/pulls/{n}/merge: Ok — мерж принят; Err —
/// сообщение для bounce («мерж не прошёл: …»). 2xx — успех; 201 —
/// поставлено расписание авто-мержа (Gitea ScheduleAutoMerge). 409
/// «already scheduled to auto merge» — повторный вызов мержа тиком на
/// уже запланированном PR: желаемое состояние уже стоит, это успех,
/// а не bounce (#1848).
pub(crate) fn classify_merge(status: u16, body: &str) -> Result<(), String> {
    if (200..300).contains(&status) {
        return Ok(());
    }
    let detail = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["message"].as_str().map(str::to_string))
        .unwrap_or_else(|| body.chars().take(120).collect());
    if status == 409 && detail.contains("already scheduled to auto merge") {
        return Ok(());
    }
    Err(if detail.is_empty() {
        format!("HTTP {status}")
    } else {
        format!("HTTP {status}: {detail}")
    })
}

pub struct GiteaPrGateway {
    /// host → токен (env GITEA_TOKENS): инстанс без записи — Foreign без
    /// API-проб (вендор-нейтральный whitelisting, ADR-088).
    tokens: HashMap<String, String>,
    http: reqwest::Client,
    /// Тестовый шов проводки (#2619): база API вместо
    /// https://{host}/api/v1 — мок-транспорт пина probe→combined.
    /// В проде всегда None.
    api_base: Option<String>,
}

impl GiteaPrGateway {
    pub fn new(tokens: HashMap<String, String>) -> Self {
        Self {
            tokens,
            api_base: None,
            http: reqwest::Client::builder()
                .user_agent(concat!("uwuwu-server/", env!("CARGO_PKG_VERSION")))
                .timeout(http_timeout())
                .build()
                .expect("reqwest client"),
        }
    }

    pub(crate) fn token_for(&self, host: &str) -> Option<&str> {
        self.tokens.get(host).map(String::as_str)
    }

    #[cfg(test)]
    pub(crate) fn with_api_base(tokens: HashMap<String, String>, api_base: String) -> Self {
        Self {
            api_base: Some(api_base),
            ..Self::new(tokens)
        }
    }

    /// GET /api/v1{path}: (HTTP-статус, JSON-тело) — None, если тело не
    /// JSON (п.2 Gitea-дока: plain-text 404 = роута нет вообще).
    async fn get(
        &self,
        host: &str,
        token: &str,
        path: &str,
    ) -> UsecaseResult<(u16, Option<Value>)> {
        let base = self
            .api_base
            .clone()
            .unwrap_or_else(|| format!("https://{host}/api/v1"));
        let resp = self
            .http
            .get(format!("{base}{path}"))
            .bearer_auth(token)
            .header("Accept", "application/json")
            .send()
            .await
            // #2466: сетевой отказ пробы — transient-класс (эпизодная
            // публикация без bounce); статусные отказы ниже остаются
            // Foreign по вендорному контракту #1269.
            .map_err(|e| UsecaseError::PrTransient(format!("transport {path}: {e}")))?;
        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| UsecaseError::PrTransient(format!("body {path}: {e}")))?;
        Ok((status, serde_json::from_str(&text).ok()))
    }

    /// Тело combined status головы: только 2xx+JSON; любой отказ
    /// (в т.ч. транспорт второго GET) — None. Тело PR в этот момент
    /// уже прочитано, и его вердикт не должен падать из-за второго
    /// вызова — единый класс отказа Unknown (#2619, ревью Low).
    pub(crate) async fn fetch_combined_body(
        &self,
        host: &str,
        token: &str,
        owner: &str,
        repo: &str,
        sha: &str,
    ) -> Option<Value> {
        match self
            .get(host, token, &combined_status_path(owner, repo, sha))
            .await
        {
            Ok((200..=299, Some(body))) => Some(body),
            Ok((status, _)) => {
                tracing::warn!(
                    event = "gitea.combined_unreadable",
                    host = %host,
                    status,
                    "combined status головы не прочитан — конвенция ADR-112"
                );
                None
            }
            Err(e) => {
                tracing::warn!(
                    event = "gitea.combined_transport",
                    host = %host,
                    error = %e,
                    "combined status головы недоступен — конвенция ADR-112"
                );
                None
            }
        }
    }

    /// Вердикт combined status одним вызовом: тело есть —
    /// classify_combined_status, нет — Unknown (ADR-112).
    pub(crate) async fn fetch_combined_ci(
        &self,
        host: &str,
        token: &str,
        owner: &str,
        repo: &str,
        sha: &str,
    ) -> CombinedCi {
        match self
            .fetch_combined_body(host, token, owner, repo, sha)
            .await
        {
            Some(body) => classify_combined_status(&body),
            None => CombinedCi::Unknown,
        }
    }
}

#[async_trait]
impl PrGateway for GiteaPrGateway {
    async fn probe(
        &self,
        _project_repo: &str,
        pr_url: Option<&str>,
        _branch: Option<&str>,
    ) -> UsecaseResult<PrProbe> {
        // url — конкретная цель вердикта: ячейка, если она распарсилась
        // (веточной пробы у Gitea нет); None — Missing без цели.
        let url = pr_url.filter(|u| !u.is_empty()).map(str::to_string);
        let Some((host, owner, repo, number)) = url.as_deref().and_then(parse_gitea_pr_url) else {
            return Ok(PrProbe {
                state: PrState::Missing,
                url: None,
                head_sha: None,
            });
        };
        let Some(token) = self.token_for(&host) else {
            tracing::info!(
                event = "gitea.foreign",
                host = %host,
                number,
                "Gitea-инстанс без записи в GITEA_TOKENS — Foreign, строка ждёт владельца"
            );
            return Ok(PrProbe {
                state: PrState::Foreign,
                url,
                head_sha: None,
            });
        };
        let (status, body) = self
            .get(
                &host,
                token,
                &format!("/repos/{owner}/{repo}/pulls/{number}"),
            )
            .await?;
        match status {
            200..=299 => match body {
                Some(body) => {
                    let (state, head_sha) = pr_probe_parts(&body);
                    // #2619: кандидат в Open с головой — дочитай combined
                    // status этой головы. Любой отказ второго GET
                    // (не-2xx, не-JSON, транспорт) — Unknown/ADR-112:
                    // уже прочитанное тело PR вердикт не теряет.
                    let state = match (&state, &head_sha) {
                        (
                            PrState::Open {
                                mergeable: true, ..
                            },
                            Some(sha),
                        ) => {
                            let verdict = self
                                .fetch_combined_ci(&host, token, &owner, &repo, sha)
                                .await;
                            refine_ci(state, verdict)
                        }
                        _ => state,
                    };
                    Ok(PrProbe {
                        state,
                        url,
                        head_sha,
                    })
                }
                None => {
                    tracing::warn!(
                        event = "gitea.not_json",
                        host = %host,
                        number,
                        "Gitea отдал success без JSON — Foreign"
                    );
                    Ok(PrProbe {
                        state: PrState::Foreign,
                        url,
                        head_sha: None,
                    })
                }
            },
            // JSON-404 — PR нет (ветка есть, bounce «PR не найден» честен):
            // цели вердикта нет — url None (контракт PrProbe, ревью Low
            // #1519); plain-text 404 — роута нет, инстанс API-нечитаем →
            // Foreign
            404 => Ok(PrProbe {
                state: if body.is_some() {
                    PrState::Missing
                } else {
                    tracing::warn!(
                        event = "gitea.no_route",
                        host = %host,
                        number,
                        "Gitea 404 без JSON (роута нет) — Foreign"
                    );
                    PrState::Foreign
                },
                url: if body.is_some() { None } else { url },
                head_sha: None,
            }),
            401 | 403 => {
                tracing::warn!(
                    event = "gitea.auth",
                    host = %host,
                    number,
                    status,
                    "Gitea отклонил токен — Foreign"
                );
                Ok(PrProbe {
                    state: PrState::Foreign,
                    url,
                    head_sha: None,
                })
            }
            500..=599 => {
                tracing::warn!(
                    event = "gitea.broken",
                    host = %host,
                    number,
                    status,
                    "Gitea-инстанс отвечает 5xx — Foreign"
                );
                Ok(PrProbe {
                    state: PrState::Foreign,
                    url,
                    head_sha: None,
                })
            }
            _ => {
                tracing::warn!(
                    event = "gitea.unreadable",
                    host = %host,
                    number,
                    status,
                    "Gitea-ответ не разобран — Foreign"
                );
                Ok(PrProbe {
                    state: PrState::Foreign,
                    url,
                    head_sha: None,
                })
            }
        }
    }

    async fn merge(&self, _project_repo: &str, pr_url: &str) -> UsecaseResult<()> {
        let Some((host, owner, repo, number)) = parse_gitea_pr_url(pr_url) else {
            return Err(UsecaseError::Pr(format!(
                "мерж: PR-URL не парсится: {pr_url}"
            )));
        };
        let Some(token) = self.token_for(&host) else {
            return Err(UsecaseError::Pr(format!(
                "merge #{number}: Gitea-инстанс {host} без токена"
            )));
        };
        let (method, url) = merge_request_parts(&host, &owner, &repo, number);
        let resp = self
            .http
            .request(method, url)
            .bearer_auth(token)
            .header("Accept", "application/json")
            .json(&merge_body())
            .send()
            .await
            .map_err(|e| UsecaseError::Pr(format!("merge transport: {e}")))?;
        let status = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        classify_merge(status, &text).map_err(|m| UsecaseError::Pr(format!("merge #{number}: {m}")))
    }
}
