//! Тесты Gitea PR-шлюза (#1269): строгий парс `/pulls/<n>` (живой фрейм
//! tool-project#31 / PR #74), классификация probe-тела (state/merged/mergeable,
//! mergeable-отсутствие → Pending по симметрии #1232), merge-вызовы и
//! ответы (успех / расписание 201 / 409 already-scheduled / пустой 405 /
//! конфликт / 404 / 401 / 5xx — пины #1848: глагол POST, тело расписания,
//! идемпотентный ретрай).

use crate::gitea::{
    classify_combined_status, classify_merge, classify_pr, merge_body, merge_request_parts,
    parse_gitea_pr_url, pr_head_sha, pr_probe_parts, refine_ci, CombinedCi, GiteaPrGateway,
};
use serde_json::json;
use std::collections::HashMap;
use uwuwu_usecase::{PrGateway, PrState};

#[test]
fn parses_gitea_pr_urls() {
    // #1269: живой фрейм tool-project#31 / PR #74
    assert_eq!(
        parse_gitea_pr_url("https://git.example.invalid/team/generator-repo/pulls/74"),
        Some((
            "git.example.invalid".into(),
            "team".into(),
            "generator-repo".into(),
            74
        ))
    );
    assert_eq!(
        parse_gitea_pr_url("https://git.saas.example/a/b/pulls/9"),
        Some(("git.saas.example".into(), "a".into(), "b".into(), 9))
    );
    assert_eq!(
        parse_gitea_pr_url("https://git.example.invalid/o/r/pulls/74/"),
        Some(("git.example.invalid".into(), "o".into(), "r".into(), 74)),
        "трейлинг-слэш не рвёт форму"
    );
}

#[test]
fn rejects_non_pr_urls() {
    assert_eq!(parse_gitea_pr_url("https://github.com/a/b/pull/5"), None);
    assert_eq!(
        parse_gitea_pr_url("https://git.example.invalid/o/r/issues/5"),
        None
    );
    assert_eq!(
        parse_gitea_pr_url("https://git.example.invalid/o/r/pull/5"),
        None
    );
    assert_eq!(
        parse_gitea_pr_url("https://git.example.invalid/o/r/pulls/abc"),
        None
    );
    assert_eq!(
        parse_gitea_pr_url("https://git.example.invalid/o/r/pulls/"),
        None
    );
    assert_eq!(
        parse_gitea_pr_url("https://git.example.invalid/o/r/pulls/5/files"),
        None
    );
    assert_eq!(parse_gitea_pr_url("мусор"), None);
}

#[test]
fn classifies_pr_body() {
    assert_eq!(classify_pr(&json!({ "merged": true })), PrState::Merged);
    assert_eq!(
        classify_pr(&json!({ "state": "closed", "merged": false })),
        PrState::Closed
    );
    assert_eq!(
        classify_pr(&json!({ "state": "open", "mergeable": true })),
        PrState::Open {
            mergeable: true,
            ci_green: true,
            ci_verified: false,
            base_fresh: true
        },
        "#1848 (решение 3): required-чеки держит форж — фабрика CI не читает; #2619: зелёный не верифицирован, проводной ci_green его не отдаст"
    );
    assert_eq!(
        classify_pr(&json!({ "state": "open", "mergeable": false })),
        PrState::Open {
            mergeable: false,
            ci_green: true,
            ci_verified: false,
            base_fresh: true
        }
    );
    assert_eq!(
        classify_pr(&json!({ "state": "open", "mergeable": null })),
        PrState::Pending,
        "инстанс ещё считает — симметрия GitHub #1232"
    );
    assert_eq!(
        classify_pr(&json!({ "state": "open" })),
        PrState::Pending,
        "mergeable отсутствует — pending, не ложный конфликт"
    );
}

/// #2619: combined status головы — единственный источник верифицированного
/// CI-вердикта Gitea-плеча; форма — как у живого PR #180/#182 foilcap
/// (все проверки pending «Waiting to run», ни одной successful).
#[test]
fn classifies_combined_status_matrix() {
    let statuses = |states: &[&str]| {
        json!({
            "state": "ignored-агрегат",
            "statuses": states.iter().map(|s| json!({ "state": s, "context": "ci" })).collect::<Vec<_>>()
        })
    };
    // живой pending-кейс PR #180/#182: ни одного successful
    assert_eq!(
        classify_combined_status(&statuses(&["pending", "pending"])),
        CombinedCi::PendingChecks
    );
    assert_eq!(
        classify_combined_status(&statuses(&["success", "pending"])),
        CombinedCi::PendingChecks
    );
    assert_eq!(
        classify_combined_status(&statuses(&["success", "success"])),
        CombinedCi::Green
    );
    assert_eq!(
        classify_combined_status(&statuses(&["success", "warning"])),
        CombinedCi::Green
    );
    assert_eq!(
        classify_combined_status(&statuses(&["success", "failure"])),
        CombinedCi::Red
    );
    assert_eq!(
        classify_combined_status(&statuses(&["error"])),
        CombinedCi::Red
    );
    // неизвестный вокбуляр состояния — fail-closed в pending, не зелёный
    assert_eq!(
        classify_combined_status(&statuses(&["weird_future_state"])),
        CombinedCi::PendingChecks
    );
    // регистр не важен
    assert_eq!(
        classify_combined_status(&statuses(&["Pending"])),
        CombinedCi::PendingChecks
    );
    // статусов нет / поле отсутствует — Unknown (конвенция ADR-112)
    assert_eq!(
        classify_combined_status(&statuses(&[])),
        CombinedCi::Unknown
    );
    assert_eq!(
        classify_combined_status(&json!({ "state": "success" })),
        CombinedCi::Unknown
    );
    assert_eq!(classify_combined_status(&json!({})), CombinedCi::Unknown);
}

#[test]
fn refine_ci_matrix() {
    let forge_held = PrState::Open {
        mergeable: true,
        ci_green: true,
        ci_verified: false,
        base_fresh: true,
    };
    // pending-чеки — Pending, не Open с ложным зелёным и не bounce-красный
    assert_eq!(
        refine_ci(forge_held, CombinedCi::PendingChecks),
        PrState::Pending
    );
    assert_eq!(
        refine_ci(forge_held, CombinedCi::Green),
        PrState::Open {
            mergeable: true,
            ci_green: true,
            ci_verified: true,
            base_fresh: true,
        }
    );
    assert_eq!(
        refine_ci(forge_held, CombinedCi::Red),
        PrState::Open {
            mergeable: true,
            ci_green: false,
            ci_verified: true,
            base_fresh: true,
        }
    );
    // Unknown сохраняет конвенцию ADR-112 как есть
    assert_eq!(refine_ci(forge_held, CombinedCi::Unknown), forge_held);
    // конфликт приоритетнее: mergeable=false refine не трогает
    let conflict = PrState::Open {
        mergeable: false,
        ci_green: true,
        ci_verified: false,
        base_fresh: true,
    };
    assert_eq!(refine_ci(conflict, CombinedCi::PendingChecks), conflict);
    assert_eq!(refine_ci(conflict, CombinedCi::Red), conflict);
    // не-Open вердикты проходят как есть
    assert_eq!(
        refine_ci(PrState::Pending, CombinedCi::Green),
        PrState::Pending
    );
    assert_eq!(refine_ci(PrState::Merged, CombinedCi::Red), PrState::Merged);
}

#[test]
fn extracts_head_sha_from_pr_body() {
    // #2526: HEAD гейта повторного тестирования — head.sha тела PR.
    assert_eq!(
        pr_head_sha(&json!({ "head": { "sha": "gitea-head" } })),
        Some("gitea-head".into())
    );
    assert_eq!(pr_head_sha(&json!({ "head": { "sha": "" } })), None);
    assert_eq!(pr_head_sha(&json!({})), None);
    // Проводка probe (#2526): вердикт и HEAD одним классификатором,
    // включая Pending при null mergeable.
    assert_eq!(
        pr_probe_parts(&json!({ "state": "open", "mergeable": null, "head": { "sha": "gh" } })),
        (PrState::Pending, Some("gh".into()))
    );
    assert_eq!(
        pr_probe_parts(&json!({ "merged": true, "head": { "sha": "mh" } })),
        (PrState::Merged, Some("mh".into()))
    );
}

#[test]
fn classifies_merge_responses() {
    assert!(classify_merge(201, "").is_ok());
    assert!(classify_merge(200, "").is_ok());
    let conflict = classify_merge(405, r#"{"message": "pull request has not been merged"}"#);
    assert!(conflict.is_err());
    assert!(conflict.unwrap_err().contains("not been merged"));
    assert!(classify_merge(404, "404 page not found").is_err());
    assert!(classify_merge(401, "unauthorized").is_err());
    assert!(
        classify_merge(500, "").unwrap_err().contains("HTTP 500"),
        "пустое тело — статус в сообщении"
    );
}

#[test]
fn merge_schedules_native_automerge() {
    // #1848: Gitea-мерж ставит нативное расписание авто-мержа (форж сам
    // держит PR до зелёных required-чеков, поллинга в фабрике нет), стиль
    // — merge как прежде
    let body = merge_body();
    assert_eq!(body["Do"], "merge");
    assert_eq!(body["merge_when_checks_succeed"], true);
}

#[test]
fn merge_uses_post_verb() {
    // Common-пин ревью #1848: классификаторные тесты не различают глагол —
    // пустой 405 у classify_merge был отказом и на сломанном PUT; возврат
    // к PUT зелёный без этого пина (у Gitea на /merge только
    // GET/POST/DELETE)
    let (method, url) = merge_request_parts("git.example.invalid", "team", "generator-repo", 134);
    assert_eq!(
        method,
        reqwest::Method::POST,
        "PUT на /merge отвечает пустым 405 — только POST"
    );
    assert!(
        url.ends_with("/repos/team/generator-repo/pulls/134/merge"),
        "{url}"
    );
}

#[test]
fn remerge_of_scheduled_pr_is_success_not_bounce() {
    // #1848: тик зовёт merge каждый проход, пока строка в Review; повторный
    // вызов на уже запланированном авто-мерже — 409 ErrAlreadyScheduledTo-
    // AutoMerge от Gitea, желаемое состояние уже стоит — успех без bounce
    let already =
        "pull request is already scheduled to auto merge when checks succeed [pull_id: 134]";
    assert!(classify_merge(409, &format!(r#"{{"message": "{already}"}}"#)).is_ok());
    // чужой 409 — обычный отказ (например конфликт мержа)
    assert!(classify_merge(409, r#"{"message": "merge conflicts"}"#).is_err());
}

#[test]
fn empty_method_not_allowed_is_error_not_success() {
    // Пустое тело при 405 — отказ (подпись чужого метода на /merge Gitea;
    // в классе уже покрыт classifies_merge_responses). НЕ пин глагола:
    // на PUT-мутации остаётся зелёным — глагол держит merge_uses_post_verb.
    assert!(classify_merge(405, "").is_err());
}

// ——— probe-шлюз без сети (детерминированные гарды деградационной матрицы) ———

#[tokio::test]
async fn probe_without_token_is_foreign_without_api_call() {
    // #1269, развилка В1: инстанс без записи в GITEA_TOKENS — Foreign без
    // API-проб (saas-класс тих, чужие инстансы не щупаются токеном);
    // сеть не зовётся — мапа токенов пуста, соединению не с чем идти
    let gw = GiteaPrGateway::new(HashMap::new());
    let probe = gw
        .probe(
            "hub/o/r",
            Some("https://git.saas.example/a/b/pulls/9"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        probe.state,
        PrState::Foreign,
        "без токена — Foreign, не Missing"
    );
}

#[tokio::test]
async fn probe_unparsable_pr_url_is_missing() {
    // не-Gitea-URL/пустая ячейка у gitea-плеча — Missing (bounce честен);
    // диспетчер такие сюда не шлёт, но шлюз не паника и не выдумывает вендора
    let gw = GiteaPrGateway::new(HashMap::new());
    let probe = gw
        .probe(
            "hub/o/r",
            Some("https://git.example.invalid/o/r/issues/5"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(probe.state, PrState::Missing);
    let probe = gw.probe("hub/o/r", None, None).await.unwrap();
    assert_eq!(probe.state, PrState::Missing);
}

#[tokio::test]
async fn probe_transport_failure_is_err() {
    // транспорт-сбой (отказ соединения на мёртвом порту) — Err, как у
    // GitHub: это не вендор-вопрос, тик прокидывает его на весь проход
    // (tick.rs:660), а не глотает в Foreign
    let gw = GiteaPrGateway::new(HashMap::from([(
        "127.0.0.1:1".to_string(),
        "tok".to_string(),
    )]));
    let err = gw
        .probe("hub/o/r", Some("https://127.0.0.1:1/o/r/pulls/5"), None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("transport"), "{err}");
}

// ——— живой e2e: реальный Gitea-инстанс (гвард UWUWU_E2E=1) ———
// Без UWUWU_E2E=1 сразу зелёный (гвард по культуре репо, образец —
// lib/qlty-review.test.ts). Живой прогон требует GITEA_TOKENS
// («host=token,...») с записью живого хоста; URL PR — в UWUWU_GITEA_PR_URL.
#[tokio::test]
async fn live_probe_real_gitea_pr_is_not_missing() {
    if std::env::var("UWUWU_E2E").as_deref() != Ok("1") {
        return;
    }
    let raw = std::env::var("GITEA_TOKENS").unwrap_or_default();
    assert!(!raw.is_empty(), "UWUWU_E2E=1: нужен GITEA_TOKENS");
    let tokens: HashMap<String, String> = raw
        .split(',')
        .filter_map(|pair| pair.trim().split_once('='))
        .map(|(h, t)| (h.trim().to_string(), t.trim().to_string()))
        .collect();
    let gw = GiteaPrGateway::new(tokens);
    // #1269, красный тест на живом фрейме: открытый PR (URL из
    // UWUWU_GITEA_PR_URL) исходно классифицировался Missing → ложный bounce;
    // шлюз обязан классифицировать его по факту (Open/Pending/Merged/Closed).
    // Сеть до инстанса флеймит (потери пакетов): транспортный Err ретраим
    // трижды — та же семантика, что у тика в проде (Err → ретрай следующим
    // тиком); не-транспортные исходы — факты, не ретраятся.
    let url = std::env::var("UWUWU_GITEA_PR_URL")
        .expect("UWUWU_E2E=1: нужен UWUWU_GITEA_PR_URL с живым URL PR Gitea");
    let mut state = None;
    for attempt in 1..=3 {
        match gw.probe("unused/repo", Some(url.as_str()), None).await {
            Ok(s) => {
                state = Some(s.state);
                break;
            }
            Err(e) if e.to_string().contains("transport") => {
                eprintln!("live probe попытка {attempt}: транспорт {e}");
            }
            Err(e) => panic!("живая проба Gitea PR, не-транспортная ошибка: {e}"),
        }
    }
    let state = state.expect("живая проба Gitea PR: транспорт не ответил за 3 попытки");
    assert!(
        !matches!(state, PrState::Missing | PrState::Foreign),
        "живой PR не Missing/Foreign, факт: {state:?}"
    );
    println!("live probe PR #74 вердикт: {state:?}");
    if let PrState::Open {
        ci_green,
        ci_verified,
        ..
    } = &state
    {
        // #2619: проводной зелёный возможен только верифицированный;
        // forge-held Open (ci_verified=false) — конвенция #1848, не успех
        assert!(
            !*ci_green || *ci_verified,
            "#1848/#2619: непроверенный зелёный в Open недопустим"
        );
    }
}
