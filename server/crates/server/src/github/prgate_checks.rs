//! Вердикт чеков PR для гейта автомержа (#2052): GraphQL-запрос
//! `statusCheckRollup`, классификация required-узлов и терминального
//! провала анализа. Вынесено из `prgate.rs` по порогу файловой сложности.

use serde_json::Value;
use uwuwu_usecase::{UsecaseError, UsecaseResult};

/// GraphQL-запрос required-чеков PR. `isRequired` — то же понятие, что
/// GitHub проверяет при мерже (classic branch protection и rulesets);
/// REST `/check-runs` такого поля не отдаёт. node id PR нужен аргументом
/// поля, он читается из ответа `GET /pulls/{n}`.
pub(super) const REQUIRED_CHECKS_QUERY: &str = r#"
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
/// Пустой срез сам по себе — не зелень: «контексты не прочитаны» от
/// «контексты прочитаны, required нет» различает вызывающий по факту
/// непустоты узлов (#2725) — иначе голова без единого рана читалась
/// как верифицированный зелёный.
pub(super) fn classify_required_checks(contexts: &[Value]) -> Option<bool> {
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

/// Разбор узлов rollup в вердикт пробы: вердикт по required, провал
/// анализа и факт «контексты прочитаны» — одним именованным значением,
/// чтобы соседние bool не переставлялись молча на месте вызова (#2725,
/// ревью раунда 1). Пустые узлы — `has_contexts=false`: голова без
/// единого рана неверифицирована при любом вердикте и mergeable.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct CiClassification {
    pub verdict: Option<bool>,
    pub analysis_failed: bool,
    pub has_contexts: bool,
}

pub(super) fn classify_contexts(nodes: &[Value]) -> CiClassification {
    CiClassification {
        verdict: classify_required_checks(nodes),
        analysis_failed: analysis_failed(nodes),
        has_contexts: !nodes.is_empty(),
    }
}

/// Терминальный провал code-scanning анализа: чек `CodeQL` или
/// `Analyze (...)` завершён с FAILURE/TIMED_OUT/ACTION_REQUIRED/
/// CANCELLED/STARTUP_FAILURE, а успешного завершения с тем же именем
/// нет (перезапуск успешен — не провал). Незавершённый анализ сюда не
/// попадает: он ещё может рассосаться сам и остаётся в классе ожидания.
pub(super) fn analysis_failed(contexts: &[Value]) -> bool {
    fn is_analysis(name: Option<&str>) -> bool {
        name.is_some_and(|n| n == "CodeQL" || n.starts_with("Analyze ("))
    }
    let mut failed: Vec<&str> = Vec::new();
    let mut succeeded: Vec<&str> = Vec::new();
    for node in contexts {
        if node["__typename"].as_str() != Some("CheckRun")
            || node["status"].as_str() != Some("COMPLETED")
        {
            continue;
        }
        let Some(name) = node["name"].as_str().filter(|n| is_analysis(Some(n))) else {
            continue;
        };
        match node["conclusion"].as_str() {
            Some("SUCCESS") => succeeded.push(name),
            Some("FAILURE")
            | Some("TIMED_OUT")
            | Some("ACTION_REQUIRED")
            | Some("CANCELLED")
            | Some("STARTUP_FAILURE") => failed.push(name),
            _ => {}
        }
    }
    failed.iter().any(|name| !succeeded.contains(name))
}

/// Разбор тела GraphQL: не-JSON/нет `data` — ошибка, а не зелёный;
/// `hasNextPage` — неполный вердикт (None = pending).
pub(super) fn graphql_contexts(body: &Value) -> UsecaseResult<Option<Vec<Value>>> {
    let data = body.get("data").filter(|d| d.is_object());
    let pr = data
        .and_then(|d| d.get("repository"))
        .and_then(|r| r.get("pullRequest"))
        .filter(|p| p.is_object());
    let Some(pr) = pr else {
        return Err(UsecaseError::Pr("pr gate graphql: нет PR в data".into()));
    };
    // Нет rollup/contexts — чеки ещё не зарепорчены: пустой набор, а не
    // ошибка; но и не зелень — вызывающий по `has_contexts=false` читает
    // вердикт пустого набора как «неизвестно» (#2725). `mergeable_state`
    // остаётся арбитром только разрешения мержа, не проводной зелени.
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
pub(super) fn decode_response(
    status: reqwest::StatusCode,
    headers: reqwest::header::HeaderMap,
    text: String,
    context: &str,
) -> UsecaseResult<Value> {
    if let Some(fail) = crate::gherr::classify(status, &headers) {
        // #2466: rate-limit/permission-отказ — инфраструктурный класс
        // пробы (PrTransient), состояние PR по ответу неизвестно.
        return Err(UsecaseError::PrTransient(format!("{context}: {fail}")));
    }
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
}
