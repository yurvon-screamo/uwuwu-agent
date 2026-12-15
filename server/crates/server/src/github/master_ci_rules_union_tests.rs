use super::super::master_ci::classify_master_ci;
use super::*;
use serde_json::json;
use uwuwu_usecase::MasterCiVerdict;

fn entry(name: &str) -> Value {
    json!({ "context": name })
}
fn required(contexts: Value) -> Value {
    json!({ "type": "required_status_checks",
            "parameters": { "required_status_checks": contexts } })
}
fn present(names: &[&str]) -> ClassicOutcome {
    ClassicOutcome::Present(names.iter().map(|s| s.to_string()).collect())
}
fn run(name: &str, conclusion: &str, url: &str) -> Value {
    json!({ "name": name, "status": "completed", "conclusion": conclusion,
            "started_at": "2026-12-15T00:00:00Z", "html_url": url })
}
fn resolve(classic: ClassicOutcome, extracted: Option<Vec<String>>) -> Vec<String> {
    resolve_required(classic, RulesOutcome::Answered(extracted))
        .expect("резолюция источника")
        .expect("достоверный набор есть")
}

// Композиции приёмки #2559 (тестер): цепочка экстрактор → резолюция →
// классификатор на расходящихся источниках и деградациях.

#[test]
fn divergent_sources_rules_failure_classifies_red() {
    // Classic требует A (успешен), ruleset — B, и B упал: union обязан
    // дать Red по B. Запись B — живая форма с integration_id (origa).
    let body = json!([required(json!([
        { "context": "B", "integration_id": 15368 }
    ]))]);
    let contexts = resolve(present(&["A"]), rules_required_contexts(&body));
    assert_eq!(contexts, vec!["A".to_string(), "B".to_string()]);
    let runs = json!({ "check_runs": [
        run("A", "success", "https://example/run/1"),
        run("B", "failure", "https://example/run/2")
    ] });
    assert_eq!(
        classify_master_ci(&contexts, &runs, &json!({ "statuses": [] })),
        MasterCiVerdict::Red {
            failed_required: vec!["B".into()],
            run_urls: vec!["https://example/run/2".into()],
        }
    );
}

#[test]
fn malformed_rules_body_keeps_classic_red() {
    // Битый required-rule (без parameters): достоверного rules-набора
    // нет, живой classic с упавшим A обязан сохранить Red по A —
    // не Uncovered и не Err.
    let body = json!([{ "type": "required_status_checks" }]);
    let extracted = rules_required_contexts(&body);
    assert_eq!(extracted, None);
    let contexts = resolve(present(&["A"]), extracted);
    let runs = json!({ "check_runs": [
        run("A", "failure", "https://example/run/1")
    ] });
    assert_eq!(
        classify_master_ci(&contexts, &runs, &json!({ "statuses": [] })),
        MasterCiVerdict::Red {
            failed_required: vec!["A".into()],
            run_urls: vec!["https://example/run/1".into()],
        }
    );
}

#[test]
fn absent_plus_rules_success_classifies_green() {
    // Ruleset-only репозиторий: classic отсутствует, rules требуют B,
    // B успешен — Green, а не Uncovered и не ложный Red.
    let body = json!([required(json!([entry("B")]))]);
    let contexts = resolve(ClassicOutcome::Absent, rules_required_contexts(&body));
    assert_eq!(contexts, vec!["B".to_string()]);
    let runs = json!({ "check_runs": [
        run("B", "success", "https://example/run/2")
    ] });
    assert_eq!(
        classify_master_ci(&contexts, &runs, &json!({ "statuses": [] })),
        MasterCiVerdict::Green
    );
}

#[test]
fn absent_plus_empty_rules_list_classifies_green() {
    // Корректный пустой required-список rules — достоверный набор:
    // Some([]) доходит до Green, а не превращается в Uncovered.
    let body = json!([required(json!([]))]);
    let extracted = rules_required_contexts(&body);
    assert_eq!(extracted, Some(vec![]));
    let contexts = resolve(ClassicOutcome::Absent, extracted);
    assert_eq!(
        classify_master_ci(&contexts, &json!({}), &json!({})),
        MasterCiVerdict::Green
    );
}
