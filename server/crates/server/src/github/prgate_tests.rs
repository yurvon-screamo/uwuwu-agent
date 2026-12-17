use super::*;
use crate::github::prgate_checks::{
    analysis_failed, classify_contexts, classify_required_checks, graphql_contexts,
    CiClassification,
};

#[test]
fn probe_status_classification_matches_owner_boundary() {
    // #2466, граница варианта 1 владельца: не-2xx не-404 — transient
    // (проба не узнала состояние PR); 404 — definitive (проба состоялась)
    use reqwest::StatusCode;
    for code in [200, 201, 204] {
        assert_eq!(
            classify_probe_status(StatusCode::from_u16(code).unwrap()),
            ProbeStatusClass::Success,
            "code={code}"
        );
    }
    assert_eq!(
        classify_probe_status(StatusCode::NOT_FOUND),
        ProbeStatusClass::NotFound
    );
    for code in [400, 401, 403, 418, 422, 429, 500, 502, 503] {
        assert_eq!(
            classify_probe_status(StatusCode::from_u16(code).unwrap()),
            ProbeStatusClass::Transient,
            "code={code}"
        );
    }
}

#[test]
fn probe_outcome_maps_instance_2391_path_to_pr_transient() {
    // #2466, тест-ревью High: точный путь инстанса #2391 — HTTP 401 при
    // PR-ячейке с URL (шаблон probe_pull) — обязан давать PrTransient с
    // нынешним текстом. Мутация-пин: замена PrTransient на Pr внутри
    // probe_outcome краснит этот тест (до шва мутация probe_pull-ветки
    // набор не ловил — петля bounce вернулась бы молча).
    use reqwest::StatusCode;
    assert_eq!(
        probe_outcome(StatusCode::UNAUTHORIZED, "probe pulls/748", false),
        ProbeOutcome::Failed(UsecaseError::PrTransient(
            "probe pulls/748: HTTP 401 Unauthorized".into()
        ))
    );
    // Тот же класс по веточному шаблону; 5xx/429 — transient везде.
    for (status, ctx) in [
        (StatusCode::FORBIDDEN, "probe by branch work/task-1"),
        (StatusCode::TOO_MANY_REQUESTS, "probe pulls/7"),
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "probe by branch work/task-1",
        ),
    ] {
        assert_eq!(
            probe_outcome(status, ctx, true),
            ProbeOutcome::Failed(UsecaseError::PrTransient(format!("{ctx}: HTTP {status}"))),
            "status={status} ctx={ctx}"
        );
    }
    // 404: probe_pull — Missing (фолбэк на веточную пробу), веточная
    // проба — definitive Pr с её шаблоном, как сегодня.
    assert_eq!(
        probe_outcome(StatusCode::NOT_FOUND, "probe pulls/748", false),
        ProbeOutcome::Missing
    );
    assert_eq!(
        probe_outcome(StatusCode::NOT_FOUND, "probe by branch work/task-1", true),
        ProbeOutcome::Failed(UsecaseError::Pr(
            "probe by branch work/task-1: HTTP 404 Not Found".into()
        ))
    );
    assert_eq!(
        probe_outcome(StatusCode::OK, "probe pulls/748", false),
        ProbeOutcome::Proceed
    );
}

#[test]
fn probe_outcome_other_non_2xx_non_404_are_transient_both_templates() {
    // #2466 (тестер, дельта-раунд): граница варианта 1 владельца —
    // «и прочие не-2xx не-404»: 400/418/422/502 на обоих шаблонах
    // пробы обязаны быть PrTransient. Пин разработчика покрывает
    // поименованные 401/403/429/500; мутант «transient только для
    // поименованных кодов, прочие — Pr» его не краснит, этот — да.
    use reqwest::StatusCode;
    for code in [400, 418, 422, 502] {
        let status = StatusCode::from_u16(code).unwrap();
        for (ctx, definitive) in [
            ("probe pulls/748", false),
            ("probe by branch work/task-1", true),
        ] {
            assert_eq!(
                probe_outcome(status, ctx, definitive),
                ProbeOutcome::Failed(UsecaseError::PrTransient(format!("{ctx}: HTTP {status}"))),
                "code={code} ctx={ctx}"
            );
        }
    }
}

#[test]
fn merge_failure_405_already_in_progress_is_typed_class() {
    // #2631: HTTP 405 + сообщение «Merge already in progress» — класс
    // PrMergeInProgress с текстом прежнего Pr-формата байт-в-байт
    // (Display «pr: …»); мутация класса краснит этот тест.
    use reqwest::StatusCode;
    let body = r#"{"message":"Merge already in progress","documentation_url":"https://docs.github.com/rest"}"#;
    let err = merge_failure(StatusCode::METHOD_NOT_ALLOWED, 813, body);
    assert!(
        err.is_pr_merge_in_progress(),
        "ожидался класс гонки мержа, получено {err:?}"
    );
    assert_eq!(
        err,
        UsecaseError::PrMergeInProgress(format!("merge #813: HTTP 405 Method Not Allowed: {body}"))
    );
    assert_eq!(
        err.to_string(),
        format!("pr: merge #813: HTTP 405 Method Not Allowed: {body}")
    );
}

#[test]
fn merge_failure_other_statuses_and_messages_stay_plain_pr() {
    // #2631, граница класса: 405 с иным сообщением, 405 с пустым телом
    // и 422 с той же фразой — прежний Pr с прежним форматом текста.
    use reqwest::StatusCode;
    let other = r#"{"message":"Pull Request is not mergeable"}"#;
    assert_eq!(
        merge_failure(StatusCode::METHOD_NOT_ALLOWED, 7, other),
        UsecaseError::Pr(format!("merge #7: HTTP 405 Method Not Allowed: {other}"))
    );
    assert_eq!(
        merge_failure(StatusCode::METHOD_NOT_ALLOWED, 7, ""),
        UsecaseError::Pr("merge #7: HTTP 405 Method Not Allowed: ".into())
    );
    let in_progress = r#"{"message":"Merge already in progress"}"#;
    assert_eq!(
        merge_failure(StatusCode::UNPROCESSABLE_ENTITY, 7, in_progress),
        UsecaseError::Pr(format!(
            "merge #7: HTTP 422 Unprocessable Entity: {in_progress}"
        ))
    );
    // Не-JSON тело с фразой: класс по сырому телу (fallback)
    assert!(merge_failure(
        StatusCode::METHOD_NOT_ALLOWED,
        7,
        "Merge already in progress"
    )
    .is_pr_merge_in_progress());
}

#[test]
fn merge_failure_json_message_field_outranks_body_phrase() {
    // #2631 (tester): поле message присутствует и отлично от фразы —
    // класс не присваивается поиском по сырому телу (фраза в hint не
    // в счёт); поле message отсутствует — fallback по сырому телу
    // (прецедент classify_merge в gitea.rs) класс присваивает.
    use reqwest::StatusCode;
    let with_other_message =
        r#"{"message":"Pull Request is not mergeable","hint":"Merge already in progress"}"#;
    assert_eq!(
        merge_failure(StatusCode::METHOD_NOT_ALLOWED, 7, with_other_message),
        UsecaseError::Pr(format!(
            "merge #7: HTTP 405 Method Not Allowed: {with_other_message}"
        ))
    );
    let without_message = r#"{"hint":"Merge already in progress"}"#;
    assert!(
        merge_failure(StatusCode::METHOD_NOT_ALLOWED, 7, without_message).is_pr_merge_in_progress(),
        "без поля message фраза в теле — класс по fallback"
    );
}

#[test]
fn base_fresh_transient_statuses_are_infrastructure_only() {
    // #2466: 401/403/429/5xx на GET свежести — transient; прочие
    // не-success (404 и подобные) остаются fail-closed false
    use reqwest::StatusCode;
    for code in [401, 403, 429, 500, 502, 503] {
        assert!(
            base_fresh_is_transient(StatusCode::from_u16(code).unwrap()),
            "code={code}"
        );
    }
    for code in [200, 404, 422] {
        assert!(
            !base_fresh_is_transient(StatusCode::from_u16(code).unwrap()),
            "code={code}"
        );
    }
}

#[test]
fn decode_response_gherr_failures_are_pr_transient() {
    // #2466 (тестер): gherr-классифицированный отказ на границе
    // GitHub-адаптера (403 permission, 429 secondary, 403 core) —
    // PrTransient: проба не узнала состояние PR, bounce ложен.
    // Мутация-пин: возврат ветки в Pr краснит этот тест, хотя
    // classify_probe_status и usecase-фейки остаются зелёными.
    use reqwest::header::{HeaderMap, HeaderValue};
    use reqwest::StatusCode;

    let headers = |pairs: &[(&'static str, &'static str)]| -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(*k, HeaderValue::from_str(v).unwrap());
        }
        h
    };
    let cases: Vec<(StatusCode, HeaderMap, &str)> = vec![
        (
            StatusCode::FORBIDDEN,
            headers(&[]),
            "HTTP 403 (not rate limit)",
        ),
        (
            StatusCode::TOO_MANY_REQUESTS,
            headers(&[("retry-after", "120")]),
            "Retry-After 120s",
        ),
        (
            StatusCode::FORBIDDEN,
            headers(&[
                ("x-ratelimit-remaining", "0"),
                ("x-ratelimit-reset", "1893456000"),
            ]),
            "rate limit (core)",
        ),
    ];
    for (status, hdrs, needle) in cases {
        let err = decode_response(status, hdrs, "{}".to_string(), "pr gate pulls/748")
            .expect_err("gherr-отказ — ошибка адаптера");
        assert!(
            err.is_pr_transient(),
            "status={status}: ожидался PrTransient, получено {err:?}"
        );
        assert!(
            err.to_string().contains("pr gate pulls/748") && err.to_string().contains(needle),
            "причина gherr доходит до текста ошибки: {err}"
        );
    }
}

#[test]
fn decode_response_passes_non_gherr_statuses_to_caller_classification() {
    // #2466 (тестер): не-gherr статусы (401/500) decode_response не
    // превращает в ошибку — их классифицирует вызывающая проба
    // (classify_probe_status → PrTransient в probe_pull). Ошибка Pr
    // прямо здесь вернула бы ложный bounce инстанса #2391.
    use reqwest::header::HeaderMap;
    use reqwest::StatusCode;
    use serde_json::json;

    let value = decode_response(
        StatusCode::UNAUTHORIZED,
        HeaderMap::new(),
        "{\"message\":\"Bad credentials\"}".to_string(),
        "pr gate pulls/748",
    )
    .expect("401 без gherr-признаков декодируется вызывающему");
    assert_eq!(value, json!({ "message": "Bad credentials" }));

    let empty = decode_response(
        StatusCode::INTERNAL_SERVER_ERROR,
        HeaderMap::new(),
        String::new(),
        "pr gate pulls/748",
    )
    .expect("пустое тело 500 декодируется вызывающему");
    assert_eq!(empty, serde_json::Value::Null);
}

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
fn pr_head_sha_extracts_head_from_pull_body() {
    // #2526: HEAD гейта повторного тестирования — head.sha тела PR;
    // извлекается до ранних возвратов Merged/Closed/Pending
    // (probe_pull зовёт функцию сразу после Proceed).
    let pending = json!({ "mergeable": null, "head": { "sha": "new-head" } });
    assert_eq!(pr_head_sha(&pending), Some("new-head".into()));
    let merged = json!({ "merged": true, "head": { "sha": "merged-head" } });
    assert_eq!(pr_head_sha(&merged), Some("merged-head".into()));
    let closed = json!({ "state": "closed", "head": { "sha": "closed-head" } });
    assert_eq!(pr_head_sha(&closed), Some("closed-head".into()));
    assert_eq!(pr_head_sha(&json!({ "head": { "sha": "" } })), None);
    assert_eq!(pr_head_sha(&json!({})), None);
}

#[test]
fn pull_early_classification_carries_head_on_every_early_return() {
    // #2526, пин проводки среза 1 (ревью Common-1): ранние возвраты
    // probe_pull идут только через classify_pull_early — Pending при
    // mergeable=null обязан нести head.sha тела, иначе гейт молча
    // разоружается ровно в окне сразу после пуша. Мутация «Pending →
    // None» в классификаторе краснит этот тест.
    let pending = json!({ "mergeable": null, "head": { "sha": "new-head" } });
    assert_eq!(
        classify_pull_early(&pending),
        Some((PrState::Pending, Some("new-head".into())))
    );
    let merged = json!({ "merged": true, "head": { "sha": "merged-head" } });
    assert_eq!(
        classify_pull_early(&merged),
        Some((PrState::Merged, Some("merged-head".into())))
    );
    let closed = json!({ "state": "closed", "merged": false, "head": { "sha": "closed-head", "ref": "work/task-409" } });
    assert_eq!(
        classify_pull_early(&closed),
        Some((
            PrState::Closed {
                head_ref: Some("work/task-409".into())
            },
            Some("closed-head".into())
        ))
    );
    // #2613: закрытое тело без head.ref — None (диспозиция демона решает)
    let closed_no_ref =
        json!({ "state": "closed", "merged": false, "head": { "sha": "closed-head" } });
    assert_eq!(
        classify_pull_early(&closed_no_ref),
        Some((
            PrState::Closed { head_ref: None },
            Some("closed-head".into())
        ))
    );
    // #2613: пустой head.ref — None, не Some("")
    let closed_empty_ref =
        json!({ "state": "closed", "merged": false, "head": { "sha": "closed-head", "ref": "" } });
    assert_eq!(
        classify_pull_early(&closed_empty_ref),
        Some((
            PrState::Closed { head_ref: None },
            Some("closed-head".into())
        ))
    );
    // открытый PR с заданным mergeable — полный путь, не ранний возврат
    let open =
        json!({ "state": "open", "merged": false, "mergeable": true, "head": { "sha": "h" } });
    assert_eq!(classify_pull_early(&open), None);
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
fn empty_contexts_have_no_required_checks() {
    // CI выключен/репо без правил — GitHub не ждёт чеков при мерже.
    // Пустой срез сам не зелень: неверифицированность пустого rollup
    // решает вызывающий по `has_contexts` (#2725), не этот вердикт.
    assert_eq!(classify_required_checks(&[]), Some(true));
}

#[test]
fn classify_contexts_pins_empty_rollup_unverified() {
    // #2725, ревью раунда 1 (Common-1): звено «узлы → has_contexts» запинено
    // напрямую — мутация `!nodes.is_empty()` обязана переворачивать этот тест.
    assert_eq!(
        classify_contexts(&[]),
        CiClassification {
            verdict: Some(true),
            analysis_failed: false,
            has_contexts: false,
        }
    );
    let unread = vec![json!({
        "__typename": "CheckRun",
        "name": "ci",
        "isRequired": false,
        "status": "COMPLETED",
        "conclusion": "SUCCESS"
    })];
    assert_eq!(
        classify_contexts(&unread),
        CiClassification {
            verdict: Some(true),
            analysis_failed: false,
            has_contexts: true,
        }
    );
    let red = vec![json!({
        "__typename": "CheckRun",
        "name": "ci",
        "isRequired": true,
        "status": "COMPLETED",
        "conclusion": "FAILURE"
    })];
    assert_eq!(
        classify_contexts(&red),
        CiClassification {
            verdict: Some(false),
            analysis_failed: false,
            has_contexts: true,
        }
    );
    let failed_analysis = vec![json!({
        "__typename": "CheckRun",
        "name": "CodeQL",
        "status": "COMPLETED",
        "conclusion": "FAILURE"
    })];
    assert_eq!(classify_contexts(&failed_analysis).analysis_failed, true);
}

#[test]
fn contexts_without_required_are_green() {
    // Контексты прочитаны, required среди них нет — зелёный вердикт
    // с `has_contexts=true` у вызывающего (#2725).
    let contexts = vec![json!({
        "__typename": "CheckRun",
        "name": "CodeQL",
        "isRequired": false,
        "status": "COMPLETED",
        "conclusion": "SUCCESS"
    })];
    assert_eq!(classify_required_checks(&contexts), Some(true));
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
    // красный required — красный, blocked/unknown — ожидание;
    // терминальные blocked (упавший анализ, behind) — bounce-красный
    // и bounce «обнови ветку» соответственно, не молчаливое ожидание.
    let open = |mergeable, ci_green| PrState::Open {
        mergeable,
        ci_green,
        ci_verified: true,
        base_fresh: true,
    };
    let stale = PrState::Open {
        mergeable: true,
        ci_green: true,
        ci_verified: true,
        base_fresh: false,
    };
    #[rustfmt::skip]
    // (mergeable, state, ci, base_fresh, expected); ci() — компактный конструктор CiClassification.
    // skip: fmt-раскрытие семиэлементных кортежей раздувало таблицу на 195 строк (Low-3 раунда 1).
    let ci = |verdict, has_contexts, analysis_failed| CiClassification {
        verdict,
        has_contexts,
        analysis_failed,
    };
    let cases = [
        // (mergeable, state, ci, base_fresh, expected)
        // конфликт с прочитанными контекстами (#2725): зелёный вердикт
        // на mergeable=false не верифицирован — проводом зелёным не читается
        (
            false,
            "dirty",
            ci(Some(true), true, false),
            true,
            PrState::Open {
                mergeable: false,
                ci_green: true,
                ci_verified: false,
                base_fresh: true,
            },
        ),
        // mergeable=false без вердикта: зелёный не проверялся (#2619)
        (
            false,
            "dirty",
            ci(None, true, false),
            true,
            PrState::Open {
                mergeable: false,
                ci_green: false,
                ci_verified: false,
                base_fresh: true,
            },
        ),
        (
            false,
            "dirty",
            ci(Some(false), true, false),
            true,
            open(false, false),
        ),
        (
            true,
            "clean",
            ci(Some(true), true, false),
            true,
            open(true, true),
        ),
        // инстанс origa#2354: GitHub подтвердил текстовый мерж против
        // текущего конца базы (clean), CI-зелёный на снимке — мерж разрешён
        // несмотря на отстающий снимок базы (вариант A, #2468)
        (
            true,
            "clean",
            ci(Some(true), true, false),
            false,
            open(true, true),
        ),
        (
            true,
            "unstable",
            ci(Some(true), true, false),
            false,
            open(true, true),
        ),
        // анализ упал, но GitHub мерж разрешает (доски без гейта) — зелёный
        (
            true,
            "clean",
            ci(Some(true), true, true),
            true,
            open(true, true),
        ),
        (
            true,
            "unstable",
            ci(Some(true), true, false),
            true,
            open(true, true),
        ),
        (
            true,
            "clean",
            ci(Some(false), true, false),
            true,
            open(true, false),
        ),
        (
            true,
            "blocked",
            ci(Some(true), true, false),
            true,
            PrState::Pending,
        ),
        // терминальный провал анализа при удерживающем PR — красный
        (
            true,
            "blocked",
            ci(Some(true), true, true),
            true,
            open(true, false),
        ),
        (
            true,
            "blocked",
            ci(None, true, false),
            true,
            PrState::Pending,
        ),
        // required ещё в работе: провал анализа вердикт не опережает
        (
            true,
            "blocked",
            ci(None, true, true),
            true,
            PrState::Pending,
        ),
        (
            true,
            "blocked",
            ci(Some(false), true, false),
            true,
            open(true, false),
        ),
        // strict-база ушла: потребитель скажет «обнови ветку»
        (
            true,
            "behind",
            ci(Some(true), true, false),
            true,
            stale.clone(),
        ),
        (
            true,
            "unknown",
            ci(Some(true), true, false),
            true,
            PrState::Pending,
        ),
        // behind без вердикта required — ещё ожидание, не bounce вслепую
        (
            true,
            "behind",
            ci(None, true, false),
            true,
            PrState::Pending,
        ),
        // красный required опережает свежесть базы
        (
            true,
            "behind",
            ci(Some(false), true, false),
            true,
            open(true, false),
        ),
        // упавший анализ опережает behind: красный, не «зелёный со stale-базой»
        (
            true,
            "behind",
            ci(Some(true), true, true),
            true,
            open(true, false),
        ),
        (
            true,
            "unstable",
            ci(None, true, false),
            true,
            PrState::Pending,
        ),
        // Тестер #2468: лаг снимка не расширяет границу варианта A —
        // разрешающее состояние без зелёного required остаётся ожиданием,
        // красный required — красным с проходом лага, behind — прежним stale
        (
            true,
            "clean",
            ci(None, true, false),
            false,
            PrState::Pending,
        ),
        (
            true,
            "unstable",
            ci(None, true, false),
            false,
            PrState::Pending,
        ),
        (
            true,
            "clean",
            ci(Some(false), true, false),
            false,
            PrState::Open {
                mergeable: true,
                ci_green: false,
                ci_verified: true,
                base_fresh: false,
            },
        ),
        (true, "behind", ci(Some(true), true, false), false, stale),
        (
            true,
            "blocked",
            ci(Some(true), true, false),
            false,
            PrState::Pending,
        ),
        // лаг + упавший анализ при разрешающем state — мерж по-прежнему разрешён
        (
            true,
            "clean",
            ci(Some(true), true, true),
            false,
            open(true, true),
        ),
        (
            true,
            "unstable",
            ci(Some(true), true, true),
            false,
            open(true, true),
        ),
        // конфликт: лаг проходит насквозь, bounce потребителя — по mergeable=false
        (
            false,
            "dirty",
            ci(Some(true), true, false),
            false,
            PrState::Open {
                mergeable: false,
                ci_green: true,
                ci_verified: false,
                base_fresh: false,
            },
        ),
        // пустой rollup (#2725): вердикт зелёный по пустому набору, но
        // контексты не прочитаны — проводная зелень не верифицирована
        (
            true,
            "clean",
            ci(Some(true), false, false),
            true,
            PrState::Open {
                mergeable: true,
                ci_green: true,
                ci_verified: false,
                base_fresh: true,
            },
        ),
        (
            false,
            "dirty",
            ci(Some(true), false, false),
            true,
            PrState::Open {
                mergeable: false,
                ci_green: true,
                ci_verified: false,
                base_fresh: true,
            },
        ),
    ];
    for (mergeable, state, ci, base_fresh, expected) in cases {
        assert_eq!(
            compose_pr_state(mergeable, state, &ci, base_fresh),
            expected,
            "mergeable={mergeable} state={state} ci={ci:?} base_fresh={base_fresh}"
        );
    }
}

#[test]
fn analysis_failed_only_on_terminal_analysis_conclusions() {
    let failed = vec![json!({
        "__typename": "CheckRun", "name": "Analyze (rust)",
        "status": "COMPLETED", "conclusion": "FAILURE"
    })];
    assert!(analysis_failed(&failed));
    // незавершённый анализ — ещё ожидание, не провал
    let running = vec![json!({
        "__typename": "CheckRun", "name": "CodeQL", "status": "IN_PROGRESS"
    })];
    assert!(!analysis_failed(&running));
    // перезапуск с успехом отменяет прошлый провал того же имени
    let retried = vec![
        json!({ "__typename": "CheckRun", "name": "CodeQL", "status": "COMPLETED", "conclusion": "FAILURE" }),
        json!({ "__typename": "CheckRun", "name": "CodeQL", "status": "COMPLETED", "conclusion": "SUCCESS" }),
    ];
    assert!(!analysis_failed(&retried));
    // провал не-анализа гейт не триггерит
    let other = vec![json!({
        "__typename": "CheckRun", "name": "Docker Build (ui)",
        "status": "COMPLETED", "conclusion": "FAILURE"
    })];
    assert!(!analysis_failed(&other));
    // отмена и сбой старта тоже терминальны на той же голове
    for conclusion in ["CANCELLED", "STARTUP_FAILURE"] {
        let terminal = vec![json!({
            "__typename": "CheckRun", "name": "Analyze (rust)",
            "status": "COMPLETED", "conclusion": conclusion
        })];
        assert!(analysis_failed(&terminal), "conclusion={conclusion}");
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

#[test]
fn analysis_failed_covers_every_terminal_conclusion_and_requires_completed() {
    // Полный перечень терминальных заключений GitHub (тестер #2052): список
    // в коде — FAILURE/TIMED_OUT/ACTION_REQUIRED/CANCELLED/STARTUP_FAILURE;
    // раунды ревью пинили FAILURE и пару CANCELLED/STARTUP_FAILURE, а
    // TIMED_OUT/ACTION_REQUIRED оставались без доказательства.
    for conclusion in [
        "FAILURE",
        "TIMED_OUT",
        "ACTION_REQUIRED",
        "CANCELLED",
        "STARTUP_FAILURE",
    ] {
        let terminal = vec![json!({
            "__typename": "CheckRun", "name": "Analyze (rust)",
            "status": "COMPLETED", "conclusion": conclusion
        })];
        assert!(analysis_failed(&terminal), "conclusion={conclusion}");
    }
    // Статус-гейт: заключение без COMPLETED ещё не терминально — анализ
    // может перезапуститься и остаться в классе ожидания.
    for status in ["IN_PROGRESS", "QUEUED"] {
        let running = vec![json!({
            "__typename": "CheckRun", "name": "Analyze (rust)",
            "status": status, "conclusion": "FAILURE"
        })];
        assert!(!analysis_failed(&running), "status={status}");
    }
}

#[test]
fn completed_required_checkrun_without_conclusion_is_pending_not_green() {
    // COMPLETED без conclusion — неполный вердикт: fail-closed в pending,
    // а не зелёный по умолчанию (тестер #2052).
    let contexts = vec![json!({
        "__typename": "CheckRun", "isRequired": true,
        "status": "COMPLETED", "conclusion": null
    })];
    assert_eq!(classify_required_checks(&contexts), None);
}

#[test]
fn required_status_context_failure_is_red() {
    // FAILURE у StatusContext — красный наравне с ERROR (тестер #2052):
    // прежний тест пинил только ERROR-ветку.
    let contexts = vec![json!({
        "__typename": "StatusContext", "context": "legacy gate",
        "isRequired": true, "state": "FAILURE"
    })];
    assert_eq!(classify_required_checks(&contexts), Some(false));
}

#[test]
fn graphql_contexts_without_nodes_is_empty_and_null_pr_is_error() {
    // contexts без nodes — пустой набор; проводной вердикт по нему решает
    // has_contexts=false вызывающего (#2725), mergeable_state — только мерж,
    // а явный null pullRequest — громкая ошибка, не пустой набор.
    let no_nodes = json!({ "data": { "repository": { "pullRequest": {
        "statusCheckRollup": { "contexts": { "pageInfo": { "hasNextPage": false } } }
    } } } });
    assert_eq!(graphql_contexts(&no_nodes).expect("read"), Some(Vec::new()));
    let null_contexts = json!({ "data": { "repository": { "pullRequest": {
        "statusCheckRollup": { "contexts": null }
    } } } });
    assert_eq!(
        graphql_contexts(&null_contexts).expect("read"),
        Some(Vec::new())
    );
    let null_pr = json!({ "data": { "repository": { "pullRequest": null } } });
    assert!(graphql_contexts(&null_pr).is_err());
}

#[tokio::test]
async fn armed_gate_short_circuits_probe_to_deferred_without_network() {
    // #2439: взведённый гейт — Deferred на входе probe, сеть не
    // трогается (токен мёртвый специально: любой сетевой путь упал бы
    // Err-транспортом, а не Deferred). Последовательный arms-then-probe;
    // гонка конкурентного arm пином не покрывается (план #2439).
    let gate = std::sync::Arc::new(crate::gherr::RestDeferGate::new());
    let now = std::time::Instant::now();
    let epoch_now = chrono::Utc::now().timestamp();
    assert!(gate.arm(
        &crate::gherr::GhFail::Core {
            reset_epoch: Some(epoch_now + 600),
        },
        now,
        epoch_now,
        std::time::Duration::from_secs(300),
    ));
    let gateway = GhPrGateway::with_gate("dead-token".into(), gate);
    let probe = gateway
        .probe(
            "o/r",
            Some("https://github.com/o/r/pull/5"),
            Some("work/task-1"),
        )
        .await
        .expect("взведённый гейт отдаёт Deferred, не Err");
    assert_eq!(
        probe.state,
        PrState::Deferred {
            reset_epoch: Some(epoch_now + 600),
            retry_after_secs: None,
        }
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
                ci_verified: true,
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
            ci_verified: true,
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
    // #2725: зелёный вердикт конфликтной головы не верифицирован —
    // проводной ci_green обязан читаться false, а не «зелень по пустому rollup»
    assert!(
        matches!(
            probe.state,
            PrState::Open {
                mergeable: false,
                ci_verified: false,
                ..
            }
        ),
        "конфликт не должен становиться Pending, вердикт — неверифицированный зелёный: {conflict} → {:?}",
        probe.state
    );
}
