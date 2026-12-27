//! Пины публичного гайда (#2446): нарезка на фикстуре, HTTP без куки
//! и без состояния, медиа-маршрут ассетов.

use super::super::http::{router, AppState};
use super::super::public_docs_split::{slug_segment, split_guide};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use std::sync::Arc;
use tower::ServiceExt;

const FIXTURE: &str = "\
# Заголовок гайда

вступление справочника

## Группа Один

преамбула группы

### Как войти в первый раз

тело один

![известная](../snapshots/board-empty.png)

![неизвестная картинка](../snapshots/nope.png)

```md
### не статья
![в заборе](../snapshots/board-empty.png)
```

### Как войти в первый раз

тело дубля

## Группа Два

### Статья два

тело два

## Assets

### Вложенная статья

тело ассет-группы
";

/// #2446: сплиттер на фикстуре — fence не режет, преамбула в первой
/// статье, дубль получает `-2`, H1 не становится статьёй.
#[test]
fn split_fixture_pins() {
    let g = split_guide(FIXTURE);
    assert_eq!(g.title, "Заголовок гайда");
    assert_eq!(g.articles.len(), 4, "статей: {}", g.articles.len());
    let first = &g.articles[0];
    assert_eq!(first.slug, "группа-один/как-войти-в-первый-раз");
    assert_eq!(first.group, "Группа Один");
    assert!(first.body.contains("преамбула группы"), "{}", first.body);
    assert!(
        first
            .body
            .contains("/api/public/docs/assets/board-empty.png"),
        "{}",
        first.body
    );
    assert!(first.body.contains("### не статья"), "{}", first.body);
    assert!(
        first.body.contains("../snapshots/board-empty.png"),
        "{}",
        first.body
    );
    assert!(
        first.body.contains("*неизвестная картинка*"),
        "{}",
        first.body
    );
    assert!(!first.body.contains("nope.png"), "{}", first.body);
    assert_eq!(g.articles[1].slug, "группа-один/как-войти-в-первый-раз-2");
    assert_eq!(g.articles[2].slug, "группа-два/статья-два");
    assert_eq!(g.articles[3].slug, "assets-2/вложенная-статья");
    assert!(
        !g.articles[1].body.contains("преамбула"),
        "{}",
        g.articles[1].body
    );
}

/// #2446: сегмент слага — регистр, пунктуация, пустой заголовок.
#[test]
fn slug_segment_pins() {
    assert_eq!(
        slug_segment("Как войти в первый раз"),
        "как-войти-в-первый-раз"
    );
    assert_eq!(slug_segment("  «Что?» — нового… "), "что-нового");
    assert_eq!(slug_segment("?!"), "statya");
}

fn app() -> axum::Router {
    let state = Arc::new(AppState {
        mode: "observe",
        wiki_db: None,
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

fn percent_encode(value: &str) -> String {
    let mut out = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

async fn get(app: &axum::Router, uri: &str) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let res = app
        .clone()
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let (parts, body) = res.into_parts();
    let bytes = body.collect().await.unwrap().to_bytes().to_vec();
    (parts.status, parts.headers, bytes)
}

/// #2446: список без куки в memory-режиме — точный слаг статьи,
/// группа, заголовок справочника, счётчик равен длине списка.
#[tokio::test]
async fn public_list_without_cookie() {
    let (status, _, bytes) = get(&app(), "/api/public/docs").await;
    assert_eq!(status, StatusCode::OK);
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(v["guide_title"], "Работа в uwuwu");
    let docs = v["docs"].as_array().expect("docs массив");
    assert_eq!(docs.len(), 21, "статей H3 в гайде: {docs:?}");
    let entry = docs
        .iter()
        .find(|d| d["slug"] == "вход-и-доступ/как-войти-в-первый-раз")
        .unwrap_or_else(|| panic!("статья входа в списке: {docs:?}"));
    assert_eq!(entry["title"], "Как войти в первый раз");
    assert_eq!(entry["group"], "Вход и доступ");
}

/// #2446: чтение статьи без куки — тело своего раздела без соседних,
/// медиа переписан на публичный путь; неизвестный слаг — 404.
#[tokio::test]
async fn public_read_and_media_without_cookie() {
    let slug = "вход-и-доступ/как-войти-в-первый-раз";
    let path = format!(
        "/api/public/docs/{}/{}",
        percent_encode("вход-и-доступ"),
        percent_encode("как-войти-в-первый-раз")
    );
    let (status, _, bytes) = get(&app(), &path).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(v["slug"], slug);
    assert_eq!(v["title"], "Как войти в первый раз");
    let body = v["body"].as_str().unwrap();
    assert!(body.contains("Откройте адрес сервера"), "{body}");
    assert!(!body.contains("Если пароль не подошёл"), "{body}");

    let board_path = format!(
        "/api/public/docs/{}/{}",
        percent_encode("задачи"),
        percent_encode("как-понять-что-происходит-в-проекте")
    );
    let (status, _, bytes) = get(&app(), &board_path).await;
    assert_eq!(status, StatusCode::OK);
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let body = v["body"].as_str().unwrap();
    assert!(
        body.contains("/api/public/docs/assets/board-empty.png"),
        "{body}"
    );
    assert!(!body.contains("../snapshots/"), "{body}");

    let (status, _, bytes) = get(&app(), "/api/public/docs/nope/nope").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(v["error"], "doc not found", "{v}");
}

/// #2446 (tester): закрытый слаг вики-стора публичным маршрутом не
/// отличается от отсутствующего документа; traversal и вложенные
/// пути ассетов — тот же 404, а не файловая система и не соседний роут.
#[tokio::test]
async fn public_closed_and_traversal_are_404() {
    for uri in [
        "/api/public/docs/Experience/Note",
        "/api/public/docs/Projects/uwuwu/README",
        "/api/public/docs/assets/..%2Fconfig.toml",
        "/api/public/docs/assets/sub/board-empty.png",
        "/api/public/docs/assets",
        "/api/public/docs/%2e%2e%2Fconfig",
    ] {
        let (status, _, bytes) = get(&app(), uri).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["error"], "doc not found", "{uri}: {v}");
    }
}

/// #2446 (tester): неизвестная картинка с пустым alt после нарезки
/// исчезает целиком — ни markdown-ссылки, ни пустой рамки-подписи.
#[test]
fn split_unknown_image_empty_alt_removed() {
    let text = "# Гайд\n\n## Группа\n\n### Статья\n\nтекст ![](../snapshots/nope.png) конец\n";
    let g = split_guide(text);
    assert_eq!(g.articles.len(), 1);
    let body = &g.articles[0].body;
    assert!(!body.contains("nope.png"), "{body}");
    assert!(!body.contains("!["), "{body}");
    assert_eq!(body, "текст  конец", "{body}");
}

/// #2446 (tester): повторный заголовок группы не должен давать
/// дублирующиеся слаги статей — слаг это ключ чтения, дубль делает
/// вторую статью недостижимой (find возвращает первую).
#[test]
fn split_duplicate_group_slugs_unique() {
    let text = "# Гайд\n\n## Группа\n\n### Статья\n\nпервое\n\n## Группа\n\n### Статья\n\nвторое\n";
    let g = split_guide(text);
    let slugs: Vec<&str> = g.articles.iter().map(|a| a.slug.as_str()).collect();
    assert_eq!(
        slugs,
        ["группа/статья", "группа/статья-2"],
        "вторая статья повторной группы получает суффикс дубля: {slugs:?}"
    );
    assert!(
        g.articles[1].body.contains("второе"),
        "{}",
        g.articles[1].body
    );
}

/// #2446: ассет известного имени — 200 image/png, неизвестного — 404.
#[tokio::test]
async fn public_asset_without_cookie() {
    let (status, headers, bytes) = get(&app(), "/api/public/docs/assets/board-empty.png").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "image/png");
    assert!(bytes.len() > 1000, "байт ассета: {}", bytes.len());
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");

    let (status, _, _) = get(&app(), "/api/public/docs/assets/nope.png").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
