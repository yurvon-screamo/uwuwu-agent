//! HTTP-presentation: /health (liveness без секретов, #2318) и
//! read-only артефакт вики GET /wiki/<slug> (uwuwu#2277, в ветке #2216).

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use deadpool_postgres::{Pool, Timeouts};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

pub struct AppState {
    pub mode: &'static str,
    /// Пул PostgreSQL вики для артефакт-маршрута; None — memory-стенд.
    pub wiki_db: Option<Pool>,
    /// Кука гейта опенкода целиком (oc_gate=<hash>) — единственный
    /// гейт артефакта вики (#2318: bearer-ветка снесена).
    pub gate_cookie: Option<Arc<String>>,
    /// Пароль формы логина веб-UI (#2366): env UWUWU_OPENCODE_PASSWORD;
    /// None — логин отключён (честный 503 на POST /login).
    pub login_password: Option<Arc<String>>,
    /// Лимитер попыток POST /login веб-UI (#2383): per-IP окно из [api].
    pub web_login_limiter: Arc<super::oauth::IpLimiter>,
    /// REST UI (#1531); None — memory-стенд.
    pub ui: Option<Arc<super::ui::UiState>>,
    /// Нативные вложения (#2374): публичная отдача
    /// `GET /attachments/{id}` без гейта (capability URL по санкции
    /// владельца); None — memory-стенд без доски/бакета.
    pub attachments: Option<Arc<uwuwu_usecase::AttachmentUseCase>>,
    /// Сервер OAuth-контура целиком (#2375): регистрация из UI
    /// идёт через него, список и удаление — через его стор;
    /// None — секции [oauth] нет, контур честно недоступен.
    pub oauth: Option<Arc<oauth_as::AuthorizationServer<super::oauth::FileClientStore>>>,
    /// Публичная очередь аналитики по ID проекта (uwuwu#3250); None —
    /// memory-стенд без досок: любой ID получает 404.
    pub analys_queue: Option<Arc<uwuwu_usecase::AnalysQueueUseCase>>,
}

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready))
        .route(
            "/attachments/{id}",
            get(super::ui_attachments::serve_attachment),
        )
        .route("/wiki/{*slug}", get(wiki_artifact))
        .merge(super::public_queue::router())
        .merge(super::public_docs::router())
        .merge(super::ui::router(state.clone()))
        .merge(super::web_ui::router(state.clone()))
        .merge(super::login::router(state.clone()))
        .merge(super::oauth::admin_router(state.clone()))
        .with_state(state)
}

/// Liveness без секретов (#2318): service/mode/version/commit.
/// Поле tick убрано — исходы тика живут в логе и сигналах, не в health.
async fn health(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(json!({
            "service": "uwuwu-server",
            "mode": state.mode,
            "version": env!("CARGO_PKG_VERSION"),
            // git-sha рантайма: Railway передаёт коммит деплоя в env
            "commit": std::env::var("RAILWAY_SNAPSHOT_ID")
                .or_else(|_| std::env::var("RAILWAY_GIT_COMMIT"))
                .unwrap_or_else(|_| "unknown".into()),
        })),
    )
}

/// Причина отказа пробы одним словом из таксономии #2491: только вариант
/// исхода checkout, не Debug с содержимым сервера и не DSN.
fn checkout_reason(e: &deadpool_postgres::PoolError) -> &'static str {
    match crate::db::pool_error_kind(e) {
        "timeout" => "checkout_timeout",
        "closed" => "checkout_closed",
        _ => "checkout_backend",
    }
}

/// Проба БД (#2491, NFT-1): checkout со своим бюджетом + SELECT 1.
/// Гарантию «ответ ≤3 с» даёт только внешний конверт на весь хендлер:
/// фазы timeout_get (wait/create/recycle по 2 с) последовательны и без
/// конверта суммируются выше бюджета. Исходы конверта и запроса пробы —
/// собственные reason в таксономии.
async fn probe_db(pool: &Pool) -> Result<(), &'static str> {
    let timeouts = Timeouts {
        wait: Some(Duration::from_secs(2)),
        create: Some(Duration::from_secs(2)),
        recycle: Some(Duration::from_secs(2)),
    };
    let inner = async {
        // Проба — второй осознанный путь взятия коннекта мимо db::checkout
        // (бюджет пробы), поэтому её отказ логируем тем же событием с
        // ctx = "api.ready", иначе сигнал виден только в HTTP-ответе пробы
        // (Low ревью #2491). Снимок — после завершения timeout_get.
        let started = std::time::Instant::now();
        let client = match pool.timeout_get(&timeouts).await {
            Ok(client) => client,
            Err(e) => {
                let status = pool.status();
                tracing::error!(
                    event = "db.pool_checkout_failed",
                    ctx = "api.ready",
                    wait_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64,
                    size = status.size,
                    max_size = status.max_size,
                    available = status.available,
                    waiting = status.waiting,
                    error = crate::db::pool_error_kind(&e),
                    "ready probe pool checkout failed"
                );
                return Err(checkout_reason(&e));
            }
        };
        client
            .query_one("SELECT 1", &[])
            .await
            .map_err(|_| "probe_query_failed")?;
        Ok(())
    };
    match tokio::time::timeout(Duration::from_secs(3), inner).await {
        Ok(result) => result,
        Err(_) => Err("budget_exceeded"),
    }
}

/// Readiness БД (#2491, NFT-1): без гейта, как /health; 200 при успехе,
/// 503 с причиной при отказе; memory-режим — честный 503 not_configured.
/// /health остаётся liveness и пробу не дублирует.
async fn ready(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let Some(pool) = &state.wiki_db else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"ready": false, "reason": "not_configured"})),
        );
    };
    match probe_db(pool).await {
        Ok(()) => (StatusCode::OK, Json(json!({"ready": true}))),
        Err(reason) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"ready": false, "reason": reason})),
        ),
    }
}

/// Гейт артефакта вики (#2277): только кука oc_gate опенкода (#2318).
/// Без гейта — 401 и тело дока не отдаётся.
pub(crate) fn gate_ok(state: &AppState, headers: &HeaderMap) -> bool {
    if let Some(cookie) = &state.gate_cookie {
        if let Some(raw) = headers
            .get(axum::http::header::COOKIE)
            .and_then(|v| v.to_str().ok())
        {
            for part in raw.split(';') {
                if part.trim() == cookie.as_str() {
                    return true;
                }
            }
        }
    }
    false
}

#[derive(Debug, Deserialize)]
struct WikiQuery {
    rev: Option<String>,
    from: Option<String>,
    to: Option<String>,
}

fn text_response(status: StatusCode, body: String) -> impl IntoResponse {
    (
        status,
        [(
            axum::http::header::CONTENT_TYPE,
            "text/markdown; charset=utf-8",
        )],
        body,
    )
}

/// Исход чтения ревизии: живой пост-образ, ревизия-удаление (строка есть,
/// content NULL) или отсутствие строки.
enum RevContent {
    Live(String),
    Deleted,
    Missing,
}

/// Контент по ревизии: пост-образ строки ревизии (rev — колонка rev).
async fn content_at_rev(pool: &Pool, slug: &str, rev: &str) -> Result<RevContent, String> {
    let client = crate::db::checkout(pool, "api.http")
        .await
        .map_err(|e| e.to_string())?;
    let row = client
        .query_opt(
            "SELECT content FROM wiki_doc_revisions WHERE slug = $1 AND rev = $2",
            &[&slug, &rev],
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(match row {
        Some(r) => match r.get::<_, Option<String>>(0) {
            Some(text) => RevContent::Live(text),
            None => RevContent::Deleted,
        },
        None => RevContent::Missing,
    })
}

/// Построчный diff двух текстов: LCS для умеренных размеров, иначе
/// общий префикс/суффикс с заменой середины. Формат — unified-подобный:
/// строки с префиксами ' ', '-', '+'.
pub fn line_diff(from: &str, to: &str) -> String {
    let a: Vec<&str> = from.lines().collect();
    let b: Vec<&str> = to.lines().collect();
    let mut out = String::new();
    // Общий префикс и суффикс снимаются всегда: середина мала в типовых правках.
    let mut pre = 0;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < a.len() - pre && suf < b.len() - pre && a[a.len() - 1 - suf] == b[b.len() - 1 - suf]
    {
        suf += 1;
    }
    for line in &a[..pre] {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    let mid_a = &a[pre..a.len() - suf];
    let mid_b = &b[pre..b.len() - suf];
    if mid_a.len() * mid_b.len() <= 250_000 {
        for op in lcs_ops(mid_a, mid_b) {
            match op {
                DiffOp::Keep(l) => {
                    out.push(' ');
                    out.push_str(l);
                }
                DiffOp::Del(l) => {
                    out.push('-');
                    out.push_str(l);
                }
                DiffOp::Add(l) => {
                    out.push('+');
                    out.push_str(l);
                }
            }
            out.push('\n');
        }
    } else {
        for line in mid_a {
            out.push('-');
            out.push_str(line);
            out.push('\n');
        }
        for line in mid_b {
            out.push('+');
            out.push_str(line);
            out.push('\n');
        }
    }
    for line in &a[a.len() - suf..] {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    out
}

enum DiffOp<'a> {
    Keep(&'a str),
    Del(&'a str),
    Add(&'a str),
}

/// LCS-дифф середины: таблица длин, обратный проход с удалением раньше вставки.
fn lcs_ops<'a>(a: &[&'a str], b: &[&'a str]) -> Vec<DiffOp<'a>> {
    let n = a.len();
    let m = b.len();
    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if a[i] == b[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let mut ops = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if a[i] == b[j] {
            ops.push(DiffOp::Keep(a[i]));
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            ops.push(DiffOp::Del(a[i]));
            i += 1;
        } else {
            ops.push(DiffOp::Add(b[j]));
            j += 1;
        }
    }
    while i < n {
        ops.push(DiffOp::Del(a[i]));
        i += 1;
    }
    while j < m {
        ops.push(DiffOp::Add(b[j]));
        j += 1;
    }
    ops
}

/// GET /wiki/<slug>: живой док; ?rev=<rev> — ревизия; ?from=&to= — diff.
/// Неизвестный слаг или rev — 404 с причиной; без гейта — 401.
async fn wiki_artifact(
    State(state): State<Arc<AppState>>,
    Path(slug): Path<String>,
    Query(q): Query<WikiQuery>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if !gate_ok(&state, &headers) {
        return text_response(StatusCode::UNAUTHORIZED, "unauthorized\n".into());
    }
    let Some(pool) = &state.wiki_db else {
        return text_response(
            StatusCode::NOT_FOUND,
            "wiki artifact unavailable in memory mode\n".into(),
        );
    };
    let slug = uwuwu_usecase::sanitize_slug(&slug);
    if slug.is_empty() {
        return text_response(StatusCode::NOT_FOUND, "empty slug\n".into());
    }
    // Diff двух ревизий — тот же носитель, что и ревизии (#2277 NFT-1).
    // Половинчатый запрос (?from без ?to и наоборот) — честный 400, не живой док.
    if q.from.is_some() != q.to.is_some() {
        return text_response(
            StatusCode::BAD_REQUEST,
            "diff requires both ?from=<rev> and ?to=<rev>\n".into(),
        );
    }
    if let (Some(from), Some(to)) = (&q.from, &q.to) {
        let from_text = match content_at_rev(pool, &slug, from).await {
            Ok(RevContent::Live(t)) => t,
            Ok(RevContent::Deleted) => String::new(),
            Ok(RevContent::Missing) => {
                return text_response(
                    StatusCode::NOT_FOUND,
                    format!("unknown revision «{from}» for «{slug}»\n"),
                )
            }
            Err(e) => return text_response(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}\n")),
        };
        let to_text = match content_at_rev(pool, &slug, to).await {
            Ok(RevContent::Live(t)) => t,
            Ok(RevContent::Deleted) => String::new(),
            Ok(RevContent::Missing) => {
                return text_response(
                    StatusCode::NOT_FOUND,
                    format!("unknown revision «{to}» for «{slug}»\n"),
                )
            }
            Err(e) => return text_response(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}\n")),
        };
        let diff = format!(
            "--- {slug}@{from}\n+++ {slug}@{to}\n{}",
            line_diff(&from_text, &to_text)
        );
        return text_response(StatusCode::OK, diff);
    }
    if let Some(rev) = &q.rev {
        return match content_at_rev(pool, &slug, rev).await {
            Ok(RevContent::Live(t)) => text_response(StatusCode::OK, t),
            Ok(RevContent::Deleted) => text_response(
                StatusCode::NOT_FOUND,
                format!("revision «{rev}» of «{slug}» is a delete (no content)\n"),
            ),
            Ok(RevContent::Missing) => text_response(
                StatusCode::NOT_FOUND,
                format!("unknown revision «{rev}» for «{slug}»\n"),
            ),
            Err(e) => text_response(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}\n")),
        };
    }
    match crate::db::checkout(pool, "api.http").await {
        Ok(client) => match client
            .query_opt("SELECT content FROM wiki_docs WHERE slug = $1", &[&slug])
            .await
        {
            Ok(Some(row)) => text_response(StatusCode::OK, row.get::<_, String>(0)),
            Ok(None) => text_response(StatusCode::NOT_FOUND, format!("unknown slug «{slug}»\n")),
            Err(e) => text_response(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}\n")),
        },
        Err(e) => text_response(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}\n")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn app() -> Router {
        app_with_pool(None)
    }

    fn app_with_pool(wiki_db: Option<Pool>) -> Router {
        let state = Arc::new(AppState {
            mode: "observe",
            wiki_db,
            gate_cookie: Some(Arc::new("oc_gate=test-hash".into())),
            login_password: None,
            web_login_limiter: Arc::new(super::super::oauth::IpLimiter::new(
                10,
                15 * 60_000,
                Arc::new(super::super::oauth::support::FakeClock::new(0)),
            )),
            ui: None,
            attachments: None,
            oauth: None,
            analys_queue: None,
        });
        router(state)
    }

    /// #2318: /health — liveness без секретов: без заголовков 200,
    /// поля tick в ответе нет, произвольный Authorization не нужен.
    #[tokio::test]
    async fn health_is_open_liveness_without_tick() {
        let res = app()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body = res.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["service"], "uwuwu-server");
        assert_eq!(json["mode"], "observe");

        assert!(json.get("tick").is_none(), "tick из /health убран: {json}");
    }

    /// #2491 NFT-1: memory-режим — честный 503 not_configured на /ready.
    #[tokio::test]
    async fn ready_in_memory_mode_is_503_not_configured() {
        let res = app()
            .oneshot(
                Request::builder()
                    .uri("/ready")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = res.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["ready"], false);
        assert_eq!(json["reason"], "not_configured");
    }

    /// #2491 NFT-1: мёртвый DSN — 503 из таксономии checkout за бюджет
    /// пробы (elapsed < 4 с: конверт 3 с + допуск планировщика), а не
    /// ожидание wait_timeout пула (15 с).
    #[tokio::test]
    async fn ready_dead_dsn_is_503_within_budget() {
        let pool = crate::db::open_pool("postgres://postgres:postgres@127.0.0.1:1/uwuwu_test")
            .expect("dead pool builds");
        let app = app_with_pool(Some(pool));
        // Закрытая БД: liveness жив прежним 200, readiness — честный 503.
        let health = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(health.status(), StatusCode::OK);
        let started = std::time::Instant::now();
        let res = app
            .oneshot(
                Request::builder()
                    .uri("/ready")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let elapsed = started.elapsed();
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = res.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["ready"], false);
        let reason = json["reason"].as_str().unwrap_or_default();
        assert!(
            matches!(
                reason,
                "checkout_timeout" | "checkout_backend" | "checkout_closed" | "budget_exceeded"
            ),
            "reason из таксономии: {json}"
        );
        assert!(
            elapsed < Duration::from_secs(4),
            "проба не висит на wait_timeout пула 15 с: {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn wiki_artifact_without_gate_is_401() {
        let res = app()
            .oneshot(
                Request::builder()
                    .uri("/wiki/Projects/uwuwu/README")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    }

    /// #2318: bearer-ветка гейта вики снесена — Authorization-заголовок
    /// гейт не открывает (только кука oc_gate).
    #[tokio::test]
    async fn wiki_artifact_with_bearer_header_is_401() {
        let res = app()
            .oneshot(
                Request::builder()
                    .uri("/wiki/Projects/uwuwu/README")
                    .header("authorization", "Bearer s3cret")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    }

    /// Кука проходит гейт (memory-режим → 404 отсутствия носителя, не 401).
    #[tokio::test]
    async fn wiki_artifact_with_cookie_in_memory_mode_is_404() {
        let res = app()
            .oneshot(
                Request::builder()
                    .uri("/wiki/Projects/uwuwu/README")
                    .header("cookie", "oc_gate=test-hash")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn line_diff_marks_changed_lines() {
        let diff = line_diff("a\nb\nc\n", "a\nx\nc\nd\n");
        assert!(diff.contains(" a\n"), "{diff}");
        assert!(diff.contains("-b\n"), "{diff}");
        assert!(diff.contains("+x\n"), "{diff}");
        assert!(diff.contains(" c\n"), "{diff}");
        assert!(diff.contains("+d\n"), "{diff}");
    }

    #[test]
    fn line_diff_empty_to_text() {
        let diff = line_diff("", "only\n");
        assert_eq!(diff, "+only\n");
    }
}
