//! Источники required-контекстов зонда master_ci (uwuwu#2559): union
//! classic branch protection и branch rules (REST rules, включая
//! rulesets организации). GraphQL `isRequired` для голого коммита без
//! PR GitHub не отдаёт, поэтому rules читаются REST-запросом; вердикты
//! по-прежнему выносит `classify_master_ci` в `master_ci`.

use super::prgate::GhPrGateway;
use serde_json::Value;

/// Исход запроса classic branch protection.
pub(super) enum ClassicOutcome {
    Present(Vec<String>),
    /// Protection отсутствует (404).
    Absent,
    Failed(String),
}

/// Исход запроса branch rules.
pub(super) enum RulesOutcome {
    /// Ответ получен: Some — достоверный required-набор, None — его нет
    /// (нет required-правила или форма ответа битая).
    Answered(Option<Vec<String>>),
    Failed(String),
}

/// Извлечение required-контекстов из ответа rules-эндпоинта. None —
/// «достоверного набора нет»: тела нет в форме массива, элемент не
/// объект, required-правило битое (нет/не объект `parameters`, нет
/// массива `required_status_checks`, запись без непустого строкового
/// `context`); хотя бы одно битое required-правило обнуляет всё.
/// Some(vec) — все required-правила корректны, vec пуст только при
/// корректном пустом списке. Правила других типов игнорируются.
pub(super) fn rules_required_contexts(body: &Value) -> Option<Vec<String>> {
    let rules = body.as_array()?;
    let mut found = false;
    let mut out: Vec<String> = Vec::new();
    for rule in rules {
        let obj = rule.as_object()?;
        if obj.get("type").and_then(Value::as_str) != Some("required_status_checks") {
            continue;
        }
        found = true;
        let checks = obj
            .get("parameters")?
            .as_object()?
            .get("required_status_checks")?
            .as_array()?;
        for check in checks {
            let context = check.as_object()?.get("context")?.as_str()?;
            if context.is_empty() {
                return None;
            }
            if !out.iter().any(|c| c == context) {
                out.push(context.to_string());
            }
        }
    }
    found.then_some(out)
}

fn union_dedup(classic: Vec<String>, rules: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in classic.into_iter().chain(rules) {
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// Резолюция пары источников (uwuwu#2559, «union всегда»): Present ×
/// Answered(Some) — дедуп-union classic-первым; Present × Answered(None)
/// и Present × Failed — classic (деградация наблюдаема warn-событием
/// адаптера); Absent × Answered(r) — r как есть (None — Uncovered у
/// вызывающего); ошибки classic не маскируются rules.
pub(super) fn resolve_required(
    classic: ClassicOutcome,
    rules: RulesOutcome,
) -> Result<Option<Vec<String>>, String> {
    match (classic, rules) {
        (ClassicOutcome::Failed(e), _) => Err(e),
        (ClassicOutcome::Present(c), RulesOutcome::Answered(Some(r))) => {
            Ok(Some(union_dedup(c, r)))
        }
        (ClassicOutcome::Present(c), _) => Ok(Some(c)),
        (ClassicOutcome::Absent, RulesOutcome::Answered(r)) => Ok(r),
        (ClassicOutcome::Absent, RulesOutcome::Failed(e)) => Err(e),
    }
}

fn classic_contexts(body: &Value) -> Vec<String> {
    body["required_status_checks"]["contexts"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|c| c.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

impl GhPrGateway {
    /// Склейка двух GET и `resolve_required`: None — ни classic, ни
    /// достоверного rules-набора; Err — отказ источника без живого
    /// classic. Деградация Present × Failed пишет warn, вердикт при
    /// этом — по classic.
    pub(super) async fn required_contexts(
        &self,
        repo: &str,
        branch: &str,
    ) -> Result<Option<Vec<String>>, String> {
        let classic = match self
            .get_owned(&format!("/repos/{repo}/branches/{branch}/protection"))
            .await
        {
            Ok((status, _)) if status.as_u16() == 404 => ClassicOutcome::Absent,
            Ok((status, body)) if status.is_success() => {
                ClassicOutcome::Present(classic_contexts(&body))
            }
            Ok((status, _)) => {
                ClassicOutcome::Failed(format!("master_ci protection {branch}: HTTP {status}"))
            }
            Err(e) => ClassicOutcome::Failed(e.to_string()),
        };
        let rules = match self
            .get_owned(&format!("/repos/{repo}/rules/branches/{branch}"))
            .await
        {
            Ok((status, body)) if status.is_success() => {
                RulesOutcome::Answered(rules_required_contexts(&body))
            }
            Ok((status, _)) => {
                RulesOutcome::Failed(format!("master_ci rules {branch}: HTTP {status}"))
            }
            Err(e) => RulesOutcome::Failed(e.to_string()),
        };
        if let (ClassicOutcome::Present(_), RulesOutcome::Failed(error)) = (&classic, &rules) {
            tracing::warn!(event = "master_ci.rules_unavailable", repo = %repo,
                branch = %branch, error = %error,
                "Branch rules недоступны: вердикт master_ci — по classic protection");
        }
        resolve_required(classic, rules)
    }
}

#[cfg(test)]
#[path = "master_ci_rules_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "master_ci_rules_union_tests.rs"]
mod union_tests;
