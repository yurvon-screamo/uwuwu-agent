//! HTTP-presentation: /health под bearer-гейтом (MCP-поверхность — срез 2)
//! и read-only артефакт вики GET /wiki/<slug> (uwuwu#2277, в ветке #2216).

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use deadpool_postgres::Pool;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use uwuwu_usecase::TickOutcome;

pub struct AppState {
    pub bearer: Arc<String>,
    pub mode: &'static str,
    pub tick: Arc<std::sync::RwLock<TickOutcome>>,
    /// Пул PostgreSQL вики для артефакт-маршрута; None — memory-стенд.
    pub wiki_db: Option<Pool>,
    /// Кука гейта опенкода целиком (oc_gate=<hash>); accepts alongside bearer.
    pub gate_cookie: Option<Arc<String>>,
    /// REST UI (#1531); None — memory-стенд.
    pub ui: Option<Arc<super::ui::UiState>>,
}

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/wiki/{*slug}", get(wiki_artifact))
        .merge(super::ui::router(state.clone()))
        .with_state(state)
}

async fn health(State(state): State<Arc<AppState>>, headers: HeaderMap) -> impl IntoResponse {
    let auth = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let token = auth.strip_prefix("Bearer ").unwrap_or_default();
    if token != *state.bearer {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "unauthorized" })),
        );
    }
    let tick = state.tick.read().expect("tick lock").clone();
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
            "tick": tick,
        })),
    )
}

/// Гейт артефакта вики (#2277): bearer сервера или кука oc_gate опенкода.
/// Без гейта — 401 и тело дока не отдаётся.
pub(crate) fn gate_ok(state: &AppState, headers: &HeaderMap) -> bool {
    let auth = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if auth.strip_prefix("Bearer ") == Some(state.bearer.as_str()) {
        return true;
    }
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
    let client = pool.get().await.map_err(|e| e.to_string())?;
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
    match pool.get().await {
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
        let state = Arc::new(AppState {
            bearer: Arc::new("s3cret".into()),
            mode: "observe",
            tick: Arc::new(std::sync::RwLock::new(TickOutcome::default())),
            wiki_db: None,
            gate_cookie: None,
            ui: None,
        });
        router(state)
    }

    #[tokio::test]
    async fn health_requires_bearer() {
        let res = app()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn health_returns_summary_with_token() {
        let res = app()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .header("authorization", "Bearer s3cret")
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
    }

    /// /health несёт состав упавших досок из TickOutcome (#1503, fork А):
    /// сериализация outcome наружу — автоматическая, пин от «потеряли
    /// поле при правке структуры».
    #[tokio::test]
    async fn health_carries_boards_failed_from_tick_outcome() {
        let tick = TickOutcome {
            boards_failed: vec!["Задачи demo-project".to_string()],
            rows_total: 5,
            ..TickOutcome::default()
        };
        let state = Arc::new(AppState {
            bearer: Arc::new("s3cret".into()),
            mode: "observe",
            tick: Arc::new(std::sync::RwLock::new(tick)),
            wiki_db: None,
            gate_cookie: None,
            ui: None,
        });
        let res = router(state)
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .header("authorization", "Bearer s3cret")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body = res.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            json["tick"]["boards_failed"],
            serde_json::json!(["Задачи demo-project"]),
            "fork А: /health несёт состав упавших досок"
        );
        assert_eq!(
            json["tick"]["rows_total"], 5,
            "outcome сериализуется целиком"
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

    #[tokio::test]
    async fn wiki_artifact_with_bearer_in_memory_mode_is_404() {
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
