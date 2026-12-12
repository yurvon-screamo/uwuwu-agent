//! Тесты классификатора GitHub-отказов (#1156): классы 403/429 по
//! заголовкам (включая комбинированный кейс), формат reset-времени,
//! graphql-детект в 200-ответе.

use crate::gherr::{classify, classify_gql_errors, format_reset, GhFail, RestDeferGate};
use chrono::{Duration, TimeZone, Utc};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::StatusCode;
use serde_json::json;
use std::time::{Duration as StdDuration, Instant};

fn hdr(pairs: &[(&str, &str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in pairs {
        map.insert(
            HeaderName::from_bytes(name.as_bytes()).expect("header name"),
            HeaderValue::from_str(value).expect("header value"),
        );
    }
    map
}

#[test]
fn core_limit_when_remaining_is_zero() {
    let headers = hdr(&[
        ("X-RateLimit-Remaining", "0"),
        ("X-RateLimit-Reset", "1800000000"),
    ]);
    let got = classify(StatusCode::FORBIDDEN, &headers);
    assert_eq!(
        got,
        Some(GhFail::Core {
            reset_epoch: Some(1800000000)
        })
    );
}

#[test]
fn core_wins_when_retry_after_also_present() {
    let headers = hdr(&[("X-RateLimit-Remaining", "0"), ("Retry-After", "60")]);
    let got = classify(StatusCode::TOO_MANY_REQUESTS, &headers);
    assert_eq!(got, Some(GhFail::Core { reset_epoch: None }));
}

#[test]
fn secondary_when_only_retry_after_is_set() {
    let headers = hdr(&[("Retry-After", "45"), ("X-RateLimit-Remaining", "4200")]);
    let got = classify(StatusCode::FORBIDDEN, &headers);
    assert_eq!(
        got,
        Some(GhFail::Secondary {
            retry_after_secs: 45
        })
    );
}

#[test]
fn permission_on_bare_403() {
    let got = classify(StatusCode::FORBIDDEN, &hdr(&[]));
    assert_eq!(got, Some(GhFail::Permission));
}

#[test]
fn other_statuses_and_success_are_not_classified() {
    assert_eq!(classify(StatusCode::NOT_FOUND, &hdr(&[])), None);
    assert_eq!(
        classify(StatusCode::CONFLICT, &hdr(&[("Retry-After", "9")])),
        None
    );
    assert_eq!(
        classify(StatusCode::OK, &hdr(&[("X-RateLimit-Remaining", "0")])),
        None,
        "успешный ответ не ошибка даже с обнулённой квотой"
    );
    assert_eq!(
        classify(StatusCode::TOO_MANY_REQUESTS, &hdr(&[])),
        None,
        "bare 429 без rate-limit признаков не классифицируется (текущее поведение)"
    );
}

#[test]
fn core_message_carries_reset_time_and_wait_minutes() {
    let reset = Utc.timestamp_opt(1800000000, 0).single().expect("epoch");
    let now = reset - Duration::minutes(8);
    let text = format_reset(1800000000, now);
    assert!(
        text.contains("2027-01-15 08:00"),
        "absolute reset time: {text}"
    );
    assert!(text.contains("~8 min"), "relative wait: {text}");
}

#[test]
fn core_message_is_loud_without_reset_header() {
    let text = GhFail::Core { reset_epoch: None }.to_string();
    assert!(text.contains("rate limit"), "class name present: {text}");
    assert!(
        text.contains("wait or defer the turn"),
        "agent recipe: {text}"
    );
}

#[test]
fn secondary_message_names_retry_after_value() {
    let text = GhFail::Secondary {
        retry_after_secs: 45,
    }
    .to_string();
    assert!(text.contains("45"), "retry seconds present: {text}");
    assert!(text.contains("secondary"), "class name present: {text}");
}

#[test]
fn permission_message_suggests_token_check() {
    let text = GhFail::Permission.to_string();
    assert!(text.contains("403"), "status present: {text}");
    assert!(text.contains("GH_TOKEN"), "recipe present: {text}");
}

#[test]
fn graphql_rate_limited_errors_are_detected() {
    let body =
        json!({ "errors": [{ "type": "RATE_LIMITED", "message": "API rate limit exceeded" }] });
    assert_eq!(
        classify_gql_errors(&body),
        Some(GhFail::Core { reset_epoch: None })
    );
}

#[test]
fn rate_limit_detects_both_github_error_formats() {
    // #1243: живой прод-ответ 23:10 UTC принёс НОВЫЙ формат
    // (type RATE_LIMIT без D, code graphql_rate_limit) — детект
    // «RATE_LIMITED» только точно его пропускал
    let legacy = json!({ "errors": [
        { "type": "RATE_LIMITED", "message": "API rate limit exceeded for user ID 1." }
    ] });
    let modern = json!({ "errors": [
        { "type": "RATE_LIMIT", "code": "graphql_rate_limit", "message": "API rate limit already exceeded" }
    ] });
    assert_eq!(
        classify_gql_errors(&legacy),
        Some(GhFail::Core { reset_epoch: None })
    );
    assert_eq!(
        classify_gql_errors(&modern),
        Some(GhFail::Core { reset_epoch: None })
    );
}

#[test]
fn graphql_unrelated_errors_and_success_are_not_classified() {
    let body =
        json!({ "errors": [{ "type": "NOT_FOUND", "message": "Could not resolve to an Issue" }] });
    assert_eq!(classify_gql_errors(&body), None);
    assert_eq!(classify_gql_errors(&json!({ "data": {} })), None);
}

/// Живые шапки GitHub 403, снятые при прогоне #1156 (17.11: дренаж
/// unauth per-IP бакета curl'ом + POST в архивное репо) — пин реальных
/// форматов: имена lowercase (HTTP/2), remaining целым, reset epoch-секундами.
#[test]
fn classify_matches_live_github_403_shapes() {
    // core-исчерпание (unauth 60/ч): remaining: 0, reset-epoch, Retry-After нет
    let core_live = hdr(&[
        ("x-ratelimit-limit", "60"),
        ("x-ratelimit-remaining", "0"),
        ("x-ratelimit-used", "60"),
        ("x-ratelimit-resource", "core"),
        ("x-ratelimit-reset", "1794878220"),
    ]);
    assert_eq!(
        classify(StatusCode::FORBIDDEN, &core_live),
        Some(GhFail::Core {
            reset_epoch: Some(1794878220)
        })
    );

    // search-семейство (unauth search 10/мин): ресурс другой, remaining: 0
    // тот же — класс core (спецификация приоритета: remaining: 0 первичен)
    let search_live = hdr(&[
        ("x-ratelimit-limit", "10"),
        ("x-ratelimit-remaining", "0"),
        ("x-ratelimit-used", "10"),
        ("x-ratelimit-resource", "search"),
        ("x-ratelimit-reset", "1794876946"),
    ]);
    assert_eq!(
        classify(StatusCode::FORBIDDEN, &search_live),
        Some(GhFail::Core {
            reset_epoch: Some(1794876946)
        })
    );

    // permission (POST issue в архивное репо): 403 с НЕнулевой квотой —
    // не rate limit, отказ доступа
    let arch_live = hdr(&[
        ("x-ratelimit-limit", "5000"),
        ("x-ratelimit-remaining", "4885"),
        ("x-ratelimit-used", "115"),
        ("x-ratelimit-resource", "core"),
        ("x-ratelimit-reset", "1794878581"),
    ]);
    assert_eq!(
        classify(StatusCode::FORBIDDEN, &arch_live),
        Some(GhFail::Permission)
    );
}

/// Reset-время в тексте по живому epoch (1794878220 = 2026-11-17 01:17 UTC):
/// Display печатает абсолют UTC (детерминирован), относительное
/// «через ~N мин» считается от часов в момент ошибки — проверяется
/// детерминированно через format_reset с фикс-настоящим.
#[test]
fn core_message_renders_live_reset_epoch() {
    let text = GhFail::Core {
        reset_epoch: Some(1794878220),
    }
    .to_string();
    assert!(text.contains("2026-11-17 01:17 UTC"), "absolute: {text}");
    assert!(text.contains("wait or defer the turn"), "recipe: {text}");
    let now = Utc.timestamp_opt(1794876940, 0).single().expect("now");
    let rendered = format_reset(1794878220, now);
    assert!(rendered.contains("2026-11-17 01:17 UTC"), "abs: {rendered}");
    assert!(rendered.contains("~21 min"), "relative: {rendered}");
}

/// Гейт #2345: Core с reset в будущем блокирует ровно до reset
/// (offset = reset - epoch_now), после дедлайна гейт пуст.
#[test]
fn rest_gate_core_with_future_reset_blocks_until_reset() {
    let gate = RestDeferGate::new();
    let t0 = Instant::now();
    let epoch_now = 1_700_000_000;
    let fail = GhFail::Core {
        reset_epoch: Some(epoch_now + 1800),
    };
    assert!(gate.arm(&fail, t0, epoch_now, StdDuration::from_secs(60)));
    assert_eq!(
        gate.blocked_until(t0 + StdDuration::from_secs(1799)),
        Some(t0 + StdDuration::from_secs(1800))
    );
    assert_eq!(
        gate.blocked_until(t0 + StdDuration::from_secs(1801)),
        None,
        "после reset гейт пуст"
    );
    let refusal = gate
        .blocked_refusal("/repos/o/r/issues/1", t0)
        .expect("активный гейт даёт локальный отказ");
    assert!(
        refusal.contains("gh rest [RATE_LIMITED]") && refusal.contains("/repos/o/r/issues/1"),
        "тег-контракт is_rate_limited + путь: {refusal}"
    );
}

/// Гейт #2345: Core без reset и с прошлым reset — дедлайн now+backoff.
#[test]
fn rest_gate_without_or_past_reset_uses_backoff() {
    let t0 = Instant::now();
    let epoch_now = 1_700_000_000;
    for fail in [
        GhFail::Core { reset_epoch: None },
        GhFail::Core {
            reset_epoch: Some(epoch_now - 10),
        },
        // абсурдный reset из заголовка (ревью #2345 Low): ни паники
        // переполнения Instant, ни гейта «навсегда» — backoff
        GhFail::Core {
            reset_epoch: Some(i64::MAX / 2),
        },
    ] {
        let gate = RestDeferGate::new();
        assert!(gate.arm(&fail, t0, epoch_now, StdDuration::from_secs(300)));
        assert_eq!(
            gate.blocked_until(t0 + StdDuration::from_secs(299)),
            Some(t0 + StdDuration::from_secs(300)),
            "{fail:?}: бэкофф вместо reset"
        );
        assert_eq!(gate.blocked_until(t0 + StdDuration::from_secs(301)), None);
    }
}

/// Гейт #2345: Secondary и Permission гейт не взводят (граница постановки).
#[test]
fn rest_gate_secondary_and_permission_do_not_arm() {
    let gate = RestDeferGate::new();
    let t0 = Instant::now();
    for fail in [
        GhFail::Secondary {
            retry_after_secs: 45,
        },
        GhFail::Permission,
    ] {
        assert!(!gate.arm(&fail, t0, 1_700_000_000, StdDuration::from_secs(300)));
    }
    assert_eq!(gate.blocked_until(t0), None);
    assert!(gate.blocked_refusal("/x", t0).is_none());
}

/// Гейт #2345: повторный arm не укорачивает действующий дедлайн.
#[test]
fn rest_gate_rearm_never_shortens_deadline() {
    let gate = RestDeferGate::new();
    let t0 = Instant::now();
    let epoch_now = 1_700_000_000;
    assert!(gate.arm(
        &GhFail::Core {
            reset_epoch: Some(epoch_now + 1800)
        },
        t0,
        epoch_now,
        StdDuration::from_secs(60)
    ));
    // второй Core с более близким reset — дедлайн прежний, arm не продлевает
    assert!(!gate.arm(
        &GhFail::Core {
            reset_epoch: Some(epoch_now + 60)
        },
        t0,
        epoch_now,
        StdDuration::from_secs(60)
    ));
    assert_eq!(
        gate.blocked_until(t0),
        Some(t0 + StdDuration::from_secs(1800))
    );
}

/// Гейт #2345 (tester): повторный arm с более поздним дедлайном продлевает
/// гейт и возвращает true — пара к пину «не укорачивает»: max из дедлайнов.
#[test]
fn rest_gate_rearm_extends_when_new_deadline_is_later() {
    let gate = RestDeferGate::new();
    let t0 = Instant::now();
    let epoch_now = 1_700_000_000;
    assert!(gate.arm(
        &GhFail::Core {
            reset_epoch: Some(epoch_now + 60)
        },
        t0,
        epoch_now,
        StdDuration::from_secs(60)
    ));
    let t1 = t0 + StdDuration::from_secs(10);
    assert!(gate.arm(
        &GhFail::Core {
            reset_epoch: Some(epoch_now + 1810)
        },
        t1,
        epoch_now + 10,
        StdDuration::from_secs(60)
    ));
    assert_eq!(
        gate.blocked_until(t1),
        Some(t1 + StdDuration::from_secs(1800)),
        "второй arm продлевает дедлайн до нового reset"
    );
}

/// Гейт #2345 (tester): в точный момент дедлайна гейт уже пуст и локальный
/// отказ не выдаётся — граница expiry, а не «ещё секунда блока».
#[test]
fn rest_gate_exact_deadline_moment_is_expired() {
    let gate = RestDeferGate::new();
    let t0 = Instant::now();
    let epoch_now = 1_700_000_000;
    assert!(gate.arm(
        &GhFail::Core {
            reset_epoch: Some(epoch_now + 1800)
        },
        t0,
        epoch_now,
        StdDuration::from_secs(60)
    ));
    let deadline = t0 + StdDuration::from_secs(1800);
    assert!(gate
        .blocked_refusal("/x", deadline - StdDuration::from_secs(1))
        .is_some());
    assert_eq!(
        gate.blocked_until(deadline),
        None,
        "ровно в дедлайне — пуст"
    );
    assert!(gate.blocked_refusal("/x", deadline).is_none());
}

/// Гейт #2345 (tester): потолок правдоподобия reset включительно —
// reset ровно через сутки даёт дедлайн до reset; на секунду дальше и при
/// reset == epoch_now срабатывает backoff вместо reset.
#[test]
fn rest_gate_reset_plausibility_boundaries() {
    let t0 = Instant::now();
    let epoch_now = 1_700_000_000;
    let backoff = StdDuration::from_secs(300);
    for (reset_offset, expected_secs) in [(86_400_i64, 86_400_u64), (86_401, 300), (0, 300)] {
        let gate = RestDeferGate::new();
        assert!(gate.arm(
            &GhFail::Core {
                reset_epoch: Some(epoch_now + reset_offset)
            },
            t0,
            epoch_now,
            backoff
        ));
        assert_eq!(
            gate.blocked_until(t0),
            Some(t0 + StdDuration::from_secs(expected_secs)),
            "reset offset {reset_offset}: дедлайн"
        );
    }
}

/// Гейт #2345 (tester): живой путь транспортов — arm_with_warn берёт
/// epoch_now из часов, поэтому будущий reset даёт дедлайн около reset,
/// а не backoff; Secondary живой путь тоже не взводит.
#[test]
fn rest_gate_arm_with_warn_uses_live_clock_reset() {
    let gate = RestDeferGate::new();
    let reset = Utc::now().timestamp() + 1800;
    let before = Instant::now();
    assert!(gate.arm_with_warn(
        &GhFail::Core {
            reset_epoch: Some(reset)
        },
        StdDuration::from_secs(60)
    ));
    let after = Instant::now();
    let deadline = gate.blocked_until(after).expect("гейт взведён");
    assert!(
        deadline > before + StdDuration::from_secs(1700)
            && deadline < after + StdDuration::from_secs(1801),
        "дедлайн около reset (1800s), не backoff (60s): {deadline:?}"
    );
    let fresh = RestDeferGate::new();
    assert!(!fresh.arm_with_warn(
        &GhFail::Secondary {
            retry_after_secs: 45
        },
        StdDuration::from_secs(60)
    ));
    assert_eq!(fresh.blocked_until(Instant::now()), None);
}
