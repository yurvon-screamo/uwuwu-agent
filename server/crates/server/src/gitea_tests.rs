//! Тесты Gitea PR-шлюза (#1269): строгий парс `/pulls/<n>` (живой фрейм
//! tool-project#31 / PR #74), классификация probe-тела (state/merged/mergeable,
//! mergeable-отсутствие → Pending по симметрии #1232), merge-вызовы и
//! ответы (успех / расписание 201 / 409 already-scheduled / пустой 405 /
//! конфликт / 404 / 401 / 5xx — пины #1848: глагол POST, тело расписания,
//! идемпотентный ретрай).

use crate::gitea::{
    classify_combined_status, classify_merge, classify_pr, combined_status_path, merge_body,
    merge_request_parts, parse_gitea_pr_url, pr_head_sha, pr_probe_parts, refine_ci, CombinedCi,
    GiteaPrGateway,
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
        classify_pr(
            &json!({ "state": "closed", "merged": false, "head": { "ref": "work/task-409", "sha": "x" } })
        ),
        PrState::Closed {
            head_ref: Some("work/task-409".into())
        },
        "#2613: Gitea несёт head.ref закрытого PR"
    );
    assert_eq!(
        classify_pr(&json!({ "state": "closed", "merged": false })),
        PrState::Closed { head_ref: None },
        "#2613: тела без head.ref — None"
    );
    assert_eq!(
        classify_pr(&json!({ "state": "closed", "merged": false, "head": { "ref": "" } })),
        PrState::Closed { head_ref: None },
        "#2613: пустой head.ref — None, не Some(\"\")"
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

/// Живая форма элемента statuses[] (ревью #2619): состояние — ключ
/// `status`; прочий набор полей — как у CommitStatus живого инстанса.
fn live_status(state: &str) -> serde_json::Value {
    json!({
        "id": 42,
        "status": state,
        "context": "ci / tests",
        "description": "ci",
        "target_url": "https://git.example.invalid/run/1",
        "created_at": "2026-12-15T00:00:00Z",
        "updated_at": "2026-12-15T00:00:00Z"
    })
}

/// #2619: combined status головы — единственный источник верифицированного
/// CI-вердикта Gitea-плеча; форма — как у живого PR #180/#182 foilcap
/// (все проверки pending «Waiting to run», ни одной successful).
#[test]
fn classifies_combined_status_matrix() {
    let statuses = |states: &[&str]| {
        json!({
            "state": "ignored-агрегат",
            "total_count": states.len(),
            "statuses": states.iter().map(|s| live_status(s)).collect::<Vec<_>>()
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
    // skipped — живая форма (codeberg.org, сверено тестером #2619):
    // элемент statuses[] со status="skipped" — не pending; neutral — туда же.
    assert_eq!(
        classify_combined_status(&statuses(&["skipped", "neutral", "success"])),
        CombinedCi::Green
    );
    // регистр вокбуляра не важен и для исходов, не только pending
    assert_eq!(
        classify_combined_status(&statuses(&["SUCCESS"])),
        CombinedCi::Green
    );
    assert_eq!(
        classify_combined_status(&statuses(&["FAILURE"])),
        CombinedCi::Red
    );
    // all-statuses (#2619): failure/error доминирует над pending в любом
    // порядке — красный фиксируется сразу, а не ждёт остальные проверки.
    assert_eq!(
        classify_combined_status(&statuses(&["failure", "pending"])),
        CombinedCi::Red
    );
    assert_eq!(
        classify_combined_status(&statuses(&["pending", "failure"])),
        CombinedCi::Red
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
    // Регрессия ревью #2619: чтение элемента по ключу `state` (агрегат
    // верхнего уровня) вместо живого `status` — элемент только с
    // `state` обязан НЕ читаться как зелёный.
    assert_eq!(
        classify_combined_status(&json!({
            "state": "success",
            "statuses": [{ "state": "success", "context": "ci" }]
        })),
        CombinedCi::PendingChecks,
        "элемент без ключа status — fail-closed pending, не Green"
    );
    // Агрегат верхнего уровня не перекрывает элементы.
    assert_eq!(
        classify_combined_status(&json!({
            "state": "success",
            "statuses": [live_status("pending")]
        })),
        CombinedCi::PendingChecks
    );
}

#[test]
fn combined_status_path_shape() {
    assert_eq!(
        combined_status_path("team", "generator-repo", "abc123"),
        "/repos/team/generator-repo/commits/abc123/status"
    );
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
        refine_ci(forge_held.clone(), CombinedCi::PendingChecks),
        PrState::Pending
    );
    assert_eq!(
        refine_ci(forge_held.clone(), CombinedCi::Green),
        PrState::Open {
            mergeable: true,
            ci_green: true,
            ci_verified: true,
            base_fresh: true,
        }
    );
    assert_eq!(
        refine_ci(forge_held.clone(), CombinedCi::Red),
        PrState::Open {
            mergeable: true,
            ci_green: false,
            ci_verified: true,
            base_fresh: true,
        }
    );
    // Unknown сохраняет конвенцию ADR-112 как есть
    assert_eq!(
        refine_ci(forge_held.clone(), CombinedCi::Unknown),
        forge_held
    );
    // конфликт приоритетнее: mergeable=false refine не трогает
    let conflict = PrState::Open {
        mergeable: false,
        ci_green: true,
        ci_verified: false,
        base_fresh: true,
    };
    assert_eq!(
        refine_ci(conflict.clone(), CombinedCi::PendingChecks),
        conflict
    );
    assert_eq!(refine_ci(conflict.clone(), CombinedCi::Red), conflict);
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

// ——— проводка probe → combined status (мок-транспорт, #2619 ревью Common) ———

#[derive(Clone)]
enum StatusStub {
    Json(u16, serde_json::Value),
    /// Сырое тело не-JSON (200 с plain-text — класс отказа Unknown).
    Raw(u16, String),
    /// Принять соединение второго GET и закрыть без ответа.
    Drop,
}

/// Локальная HTTP-подложка Gitea: тело PR — всегда 200 json, путь
/// /commits/{sha}/status — по стабу. Возвращает адрес подложки.
async fn stub_gitea(pr_body: serde_json::Value, stub: StatusStub) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("stub bind");
    let addr = listener.local_addr().expect("stub addr");
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let pr_body = pr_body.clone();
            let stub = stub.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 16384];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let (code, text) = if req.contains("/status") {
                    match stub {
                        StatusStub::Json(code, body) => (code, body.to_string()),
                        StatusStub::Raw(code, text) => (code, text),
                        StatusStub::Drop => return,
                    }
                } else {
                    (200, pr_body.to_string())
                };
                let resp = format!(
                    "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                    text.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    addr.to_string()
}

async fn probe_with_stub(stub: StatusStub) -> PrState {
    let pr_body = json!({ "state": "open", "mergeable": true, "head": { "sha": "headsha" } });
    probe_with_stub_body(pr_body, stub).await
}

async fn probe_with_stub_body(pr_body: serde_json::Value, stub: StatusStub) -> PrState {
    let addr = stub_gitea(pr_body, stub).await;
    let gw = GiteaPrGateway::with_api_base(
        HashMap::from([(addr.clone(), "tok".to_string())]),
        format!("http://{addr}"),
    );
    gw.probe("hub/o/r", Some(&format!("http://{addr}/o/r/pulls/7")), None)
        .await
        .expect("probe подложки")
        .state
}

fn combined_body(states: &[&str]) -> serde_json::Value {
    json!({
        "state": "pending",
        "total_count": states.len(),
        "statuses": states.iter().map(|s| live_status(s)).collect::<Vec<_>>()
    })
}

#[tokio::test]
async fn probe_pending_statuses_yield_pending() {
    // Живой кейс #180/#182 через проводку: pending головы — Pending, не Open.
    assert_eq!(
        probe_with_stub(StatusStub::Json(
            200,
            combined_body(&["pending", "pending"])
        ))
        .await,
        PrState::Pending
    );
}

#[tokio::test]
async fn probe_success_statuses_yield_verified_green() {
    assert_eq!(
        probe_with_stub(StatusStub::Json(
            200,
            combined_body(&["success", "success"])
        ))
        .await,
        PrState::Open {
            mergeable: true,
            ci_green: true,
            ci_verified: true,
            base_fresh: true,
        }
    );
}

#[tokio::test]
async fn probe_failure_status_yields_verified_red() {
    assert_eq!(
        probe_with_stub(StatusStub::Json(
            200,
            combined_body(&["success", "failure"])
        ))
        .await,
        PrState::Open {
            mergeable: true,
            ci_green: false,
            ci_verified: true,
            base_fresh: true,
        }
    );
}

#[tokio::test]
async fn probe_status_http500_yields_forge_held() {
    assert_eq!(
        probe_with_stub(StatusStub::Json(500, json!({ "message": "boom" }))).await,
        PrState::Open {
            mergeable: true,
            ci_green: true,
            ci_verified: false,
            base_fresh: true,
        },
        "не-2xx второго GET — конвенция ADR-112, тело PR не теряется"
    );
}

#[tokio::test]
async fn probe_status_transport_drop_yields_forge_held() {
    // Ревью Low #2619: обрыв соединения именно на combined status —
    // тот же Unknown, а не Err всей пробы.
    assert_eq!(
        probe_with_stub(StatusStub::Drop).await,
        PrState::Open {
            mergeable: true,
            ci_green: true,
            ci_verified: false,
            base_fresh: true,
        }
    );
}

#[tokio::test]
async fn probe_status_non_json_yields_forge_held() {
    // 2xx с не-JSON телом второго GET — тот же Unknown, что 500/drop:
    // тело PR уже прочитано, проба его не теряет.
    assert_eq!(
        probe_with_stub(StatusStub::Raw(200, "not json".into())).await,
        PrState::Open {
            mergeable: true,
            ci_green: true,
            ci_verified: false,
            base_fresh: true,
        }
    );
}

#[tokio::test]
async fn probe_conflicting_pr_ignores_pending_statuses() {
    // mergeable=false: refine не трогает — bounce конфликта приоритетнее
    // ожидания чеков; проводка пробы pending-статусы в Pending не уводит.
    let pr_body = json!({ "state": "open", "mergeable": false, "head": { "sha": "headsha" } });
    assert_eq!(
        probe_with_stub_body(pr_body, StatusStub::Json(200, combined_body(&["pending"]))).await,
        PrState::Open {
            mergeable: false,
            ci_green: true,
            ci_verified: false,
            base_fresh: true,
        }
    );
}

#[tokio::test]
async fn probe_missing_head_sha_stays_forge_held() {
    // Без head.sha combined status читать не по чему: конвенция ADR-112,
    // а не вызов /commits//status и не Pending.
    let pr_body = json!({ "state": "open", "mergeable": true });
    assert_eq!(
        probe_with_stub_body(pr_body, StatusStub::Json(200, combined_body(&["pending"]))).await,
        PrState::Open {
            mergeable: true,
            ci_green: true,
            ci_verified: false,
            base_fresh: true,
        }
    );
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
    let mut found = None;
    for attempt in 1..=3 {
        match gw.probe("unused/repo", Some(url.as_str()), None).await {
            Ok(s) => {
                found = Some(s);
                break;
            }
            Err(e) if e.to_string().contains("transport") => {
                eprintln!("live probe попытка {attempt}: транспорт {e}");
            }
            Err(e) => panic!("живая проба Gitea PR, не-транспортная ошибка: {e}"),
        }
    }
    let probe = found.expect("живая проба Gitea PR: транспорт не ответил за 3 попытки");
    let state = &probe.state;
    assert!(
        !matches!(state, PrState::Missing | PrState::Foreign),
        "живой PR не Missing/Foreign, факт: {state:?}"
    );
    println!("live probe PR #74 вердикт: {state:?}");
    // #2619 ревью Low: живой пин сверяет ФОРМУ combined status, а не
    // внутреннюю согласованность — именно неверный ключ `state`
    // вместо живого `status` такой assert и пропустил.
    assert_live_combined_form(&gw, &url, &probe).await;
}

/// Живая форма combined status ↔ вердикт пробы: плоский поток,
/// каждый отсутствующий кусок — тихий выход (гейт уже проверил базу).
async fn assert_live_combined_form(gw: &GiteaPrGateway, url: &str, probe: &uwuwu_usecase::PrProbe) {
    let Some((host, owner, repo, _)) = parse_gitea_pr_url(url) else {
        return;
    };
    let Some(sha) = probe.head_sha.as_deref() else {
        return;
    };
    let Some(token) = gw.token_for(&host) else {
        return;
    };
    let Some(body) = gw
        .fetch_combined_body(&host, token, &owner, &repo, sha)
        .await
    else {
        return;
    };
    let Some(statuses) = body["statuses"].as_array().filter(|a| !a.is_empty()) else {
        return;
    };
    for el in statuses {
        assert_live_status_vocab(el);
    }
    // Классификатор по живой форме обязан сойтись с вердиктом пробы.
    assert_verdict_matches(&probe.state, classify_combined_status(&body));
}

/// Живой элемент statuses[] обязан нести ключ `status` известного вокбуляра.
fn assert_live_status_vocab(el: &serde_json::Value) {
    let s = el["status"]
        .as_str()
        .expect("живой элемент statuses[] обязан нести ключ status");
    assert!(
        matches!(
            s.to_ascii_lowercase().as_str(),
            "pending" | "success" | "error" | "failure" | "warning" | "skipped" | "neutral"
        ),
        "живое состояние статуса вне известного вокбуляра: {s}"
    );
}

/// Классификатор живой формы ↔ вердикт пробы (пинь формы #2619).
fn assert_verdict_matches(state: &PrState, verdict: CombinedCi) {
    match verdict {
        CombinedCi::Green => assert!(
            matches!(
                state,
                PrState::Open {
                    ci_verified: true,
                    ci_green: true,
                    ..
                }
            ),
            "живой Green без verified Open: {state:?}"
        ),
        CombinedCi::Red => assert!(
            matches!(
                state,
                PrState::Open {
                    ci_verified: true,
                    ci_green: false,
                    ..
                }
            ),
            "живой Red без verified red Open: {state:?}"
        ),
        CombinedCi::PendingChecks => assert!(
            matches!(state, PrState::Pending),
            "живой pending без Pending пробы: {state:?}"
        ),
        CombinedCi::Unknown => assert!(
            matches!(
                state,
                PrState::Open {
                    ci_verified: false,
                    ..
                }
            ),
            "живой Unknown без forge-held Open: {state:?}"
        ),
    }
}
