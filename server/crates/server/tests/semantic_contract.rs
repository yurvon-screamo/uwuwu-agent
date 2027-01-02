//! Интеграционные пины #1687: HTTP-контракт клиента Ollama, честная
//! деградация при мёртвом маршруте, снятие квотных реликтов Gemini и
//! событие полноты индекса. Только тест-код: поверх зеркала `src/search`
//! (крейт бинарный, lib-таргета нет), прода не тронута.
//! Один файл на предмет: каждое зеркало компилирует и гоняет зеркало.

#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;
mod search;

use std::collections::HashMap;
use std::fmt::Debug;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex, Once, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use search::pg_backend::PgSemanticBackend;
use search::semantic::{embed_model, search_dims, ClientTimeouts, Embedder, OllamaEmbeddings};
use search::support::{pg_test, FakeWiki, FixedEmbedder, FlakyEmbedder, FlakyMode};
use serde_json::Value;
use tracing::field::{Field, Visit};
use tracing_subscriber::layer::{Context, Layer};
use tracing_subscriber::prelude::*;
use uwuwu_usecase::{SearchUseCase, SemanticBackend, WikiRepo};

// ——— mock /api/embed ———

struct HttpRequest {
    line: String,
    body: String,
}

/// One-shot mock `/api/embed`: помнит request line и тело каждого вызова,
/// отвечает векторами по числу присланных текстов. Deadline не даёт потоку
/// ждать вечно, если клиент прислал меньше вызовов, чем ожидалось.
struct MockEmbed {
    url: String,
    requests: Arc<Mutex<Vec<HttpRequest>>>,
    handle: Option<JoinHandle<()>>,
}

/// Читает запрос целиком: request line + тело по Content-Length.
fn read_request(sock: &mut std::net::TcpStream) -> Option<HttpRequest> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        let n = match sock.read(&mut tmp) {
            Ok(0) | Err(_) => return None,
            Ok(n) => n,
        };
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let len: usize = head
        .lines()
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .expect("Content-Length в запросе");
    while buf.len() < header_end + len {
        let n = match sock.read(&mut tmp) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        buf.extend_from_slice(&tmp[..n]);
    }
    Some(HttpRequest {
        line: head.lines().next().unwrap_or_default().to_string(),
        body: String::from_utf8_lossy(&buf[header_end..header_end + len]).into_owned(),
    })
}

fn accept_with_deadline(listener: &TcpListener, deadline: Instant) -> Option<std::net::TcpStream> {
    loop {
        match listener.accept() {
            Ok((sock, _)) => return Some(sock),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return None;
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(_) => return None,
        }
    }
}

impl MockEmbed {
    fn spawn(expected: usize) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock");
        listener.set_nonblocking(true).expect("nonblocking");
        let url = format!("http://{}", listener.local_addr().expect("addr"));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&requests);
        let handle = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            for _ in 0..expected {
                let mut sock = match accept_with_deadline(&listener, deadline) {
                    Some(sock) => sock,
                    None => return,
                };
                let _ = sock.set_read_timeout(Some(Duration::from_secs(5)));
                let req = match read_request(&mut sock) {
                    Some(req) => req,
                    None => return,
                };
                let inputs = serde_json::from_str::<Value>(&req.body).expect("json body")["input"]
                    .as_array()
                    .expect("input — массив")
                    .len();
                sink.lock().expect("lock").push(req);
                let answer = serde_json::json!({
                    "model": embed_model(),
                    "embeddings": vec![vec![0.0f32; search_dims()]; inputs],
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    answer.len(),
                    answer
                );
                let _ = sock.write_all(resp.as_bytes());
                let _ = sock.flush();
            }
        });
        Self {
            url,
            requests,
            handle: Some(handle),
        }
    }

    fn requests(&self) -> Vec<HttpRequest> {
        self.requests
            .lock()
            .expect("lock")
            .iter()
            .map(|r| HttpRequest {
                line: r.line.clone(),
                body: r.body.clone(),
            })
            .collect()
    }
}

impl Drop for MockEmbed {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn inputs(body: &str) -> Vec<String> {
    serde_json::from_str::<Value>(body).expect("json body")["input"]
        .as_array()
        .expect("input — массив")
        .iter()
        .map(|v| v.as_str().expect("строка").to_string())
        .collect()
}

/// Пин контракта #1687: `POST /api/embed` с явной моделью `:740m`, query шлёт
/// ровно один текст с task-префиксом, документы — title/text-префиксы.
#[tokio::test]
async fn request_contract_pins_method_path_model_and_prefixes() {
    let mock = MockEmbed::spawn(2);
    let client = OllamaEmbeddings::new(mock.url.clone(), embed_model().to_string());

    let qv = client
        .embed_query("лимиты эмбеддингов")
        .await
        .expect("живой query-контракт");
    assert_eq!(qv.len(), search_dims(), "query-вектор 768-dim");
    let docs = vec![
        ("Projects/x".to_string(), "текст один".to_string()),
        (String::new(), "без тайтла".to_string()),
    ];
    let dv = client.embed_docs(&docs).await.expect("батч docs");
    assert_eq!(dv.len(), 2, "по вектору на документ");

    let requests = mock.requests();
    assert_eq!(requests.len(), 2, "query и батч — два вызова /api/embed");
    for req in &requests {
        assert_eq!(req.line, "POST /api/embed HTTP/1.1", "метод и путь");
    }
    let query: Value = serde_json::from_str(&requests[0].body).expect("query json");
    assert_eq!(query["model"], Value::String(embed_model().to_string()));
    assert_eq!(
        query["input"],
        serde_json::json!(["task: search result | query: лимиты эмбеддингов"]),
        "query — ровно один текст с task-префиксом"
    );
    let batch: Value = serde_json::from_str(&requests[1].body).expect("batch json");
    assert_eq!(batch["model"], Value::String(embed_model().to_string()));
    assert_eq!(
        batch["input"],
        serde_json::json!([
            "title: Projects/x | text: текст один",
            "title: none | text: без тайтла",
        ]),
        "doc-контракт с непустым/пустым тайтлом"
    );
}

/// uwuwu#1726: батч и таймауты — значения из конфига, без литералов в тесте.
/// Правка ключа [search] не требует правки кода или теста.
#[tokio::test]
async fn batch_size_and_timeouts_follow_config() {
    use uwuwu_usecase::runtime_values;
    let timeouts = ClientTimeouts::default();
    assert_eq!(
        timeouts.connect,
        Duration::from_secs(runtime_values::connect_secs())
    );
    assert_eq!(
        timeouts.query_total,
        Duration::from_secs(runtime_values::query_total_secs())
    );
    assert_eq!(
        timeouts.batch_total,
        Duration::from_secs(runtime_values::batch_total_secs())
    );

    let batch = runtime_values::embed_batch();
    let mock = MockEmbed::spawn(2);
    let client = OllamaEmbeddings::new(mock.url.clone(), embed_model());
    let docs: Vec<_> = (0..batch + 2)
        .map(|i| (format!("T{i}"), format!("текст {i}")))
        .collect();
    let vecs = client.embed_docs(&docs).await.expect("два батча");
    assert_eq!(vecs.len(), batch + 2);

    let requests = mock.requests();
    assert_eq!(requests.len(), 2, "два вызова: батч и хвост");
    assert_eq!(inputs(&requests[0].body).len(), batch, "первый батч");
    assert_eq!(inputs(&requests[1].body).len(), 2, "второй батч: хвост");
}

/// NFT-1: URL задан, но Ollama недоступна — секция semantic честно пишет
/// причину, полнотекст продолжает выдавать попадания по накопленному индексу.
#[tokio::test]
async fn dead_ollama_renders_unavailable_while_fulltext_lives() {
    const SLUG: &str = "Experience/platform/Пин деградации Ollama";
    const DOC: &str = "# Пин\n\nRailway деплой идёт мержем в master.";
    let Some(pg) = pg_test("semantic-contract-dead").await else {
        return;
    };
    let wiki: Arc<dyn WikiRepo> = Arc::new(FakeWiki {
        docs: HashMap::from([(SLUG.to_string(), (DOC.to_string(), "sha-test".to_string()))]),
    });

    // Индекс сеется рабочим эмбеддером; затем бекенд переоткрывается с
    // клиентом на закрытом порту — то состояние, что даёт прод при битом релее.
    {
        let seed =
            PgSemanticBackend::open(pg.pool.clone(), wiki.clone(), None, Arc::new(FixedEmbedder))
                .await
                .expect("seed open");
        search::wiki_mirror::mirror_wiki_slugs(&pg.pool, &[SLUG]).await;
        seed.sync_index(10).await.expect("seed sync");
    }
    let dead = Arc::new(OllamaEmbeddings::new(
        "http://127.0.0.1:1".to_string(),
        embed_model().to_string(),
    ));
    let backend = PgSemanticBackend::open(pg.pool.clone(), wiki, None, dead)
        .await
        .expect("reopen с мертвым клиентом");
    let uc = SearchUseCase {
        semantic: Some(Arc::new(backend)),
    };

    let hits = uc.search("railway деплой", 5).await.expect("search ok");

    assert!(
        hits.iter()
            .any(|h| h.section == "fulltext" && h.slug == SLUG),
        "FTS жив при отказе Ollama, факт: {hits:?}"
    );
    let semantic = hits
        .iter()
        .find(|h| h.section == "semantic")
        .expect("секция semantic присутствует");
    assert!(
        semantic.slug.contains("unavailable")
            && semantic.slug.contains("ollama-embeddings")
            && semantic.slug.contains("transport"),
        "честная причина транспортного отказа, факт: {semantic:?}"
    );
    pg.cleanup().await;
}

/// Емкостный гард прод-тика (в проде — `SEMANTIC_SYNC_BUDGET = 512`) — не квота:
/// тест держит механизм на дешёвом явном значении 19,
/// остаток доезжает следующим тиком, третий тик — no-op.
#[tokio::test]
async fn sync_capacity_guard_limits_tick_to_19_docs() {
    let Some(pg) = pg_test("semantic-contract-capacity").await else {
        return;
    };
    let docs: HashMap<String, (String, String)> = (0..21)
        .map(|i| {
            (
                format!("Experience/platform/Пин гарда {i}"),
                (
                    format!("# Пин {i}\n\nТекст документа номер {i}."),
                    format!("sha-{i}"),
                ),
            )
        })
        .collect();
    let wiki = Arc::new(FakeWiki { docs: docs.clone() });
    let backend = PgSemanticBackend::open(pg.pool.clone(), wiki, None, Arc::new(FixedEmbedder))
        .await
        .expect("open");
    search::wiki_mirror::mirror_wiki(&pg.pool, &docs).await;

    assert_eq!(backend.sync_index(19).await.expect("тик 1"), 19);
    assert_eq!(backend.sync_index(19).await.expect("тик 2"), 2);
    assert_eq!(backend.sync_index(19).await.expect("тик 3"), 0);
    pg.cleanup().await;
}

/// Дедуп чанков при переиндексации (#2612): неизменный абзац не
/// переписывается (тот же ctid кортежа), изменившийся — новый кортеж
/// с новым текстом. Прежняя семантика «DELETE+INSERT всех чанков»
/// этот тест не проходит.
#[tokio::test]
async fn reindex_reuses_unchanged_chunks() {
    let Some(pg) = pg_test("dedup-chunks").await else {
        return;
    };
    let slug = "Experience/platform/Дедуп чанков";
    // Заголовок — чанк 0; два абзаца длиннее chunk_chars (1200) —
    // чанки 1 и 2. Меняется только чанк 2.
    let para1 = format!("# Дедуп\n\n{}", "первый абзац про деплой. ".repeat(80));
    let para2_old = "второй абзац про поиск. ".repeat(80);
    let para2_new = "второй абзац, переписанный про хранение. ".repeat(80);
    let doc = |para2: &str| format!("{para1}\n\n{para2}");
    let wiki_of = |md: String, sha: &str| {
        Arc::new(FakeWiki {
            docs: HashMap::from([(slug.to_string(), (md, sha.to_string()))]),
        })
    };
    let ctids = |pool: &deadpool_postgres::Pool| {
        let pool = pool.clone();
        let slug = slug.to_string();
        async move {
            let client = pool.get().await.expect("client");
            let rows = client
                .query(
                    "SELECT idx, ctid::text, text FROM search_chunks WHERE slug = $1 ORDER BY idx",
                    &[&slug],
                )
                .await
                .expect("chunks");
            rows.iter()
                .map(|r| {
                    (
                        r.get::<_, i32>(0),
                        r.get::<_, String>(1),
                        r.get::<_, String>(2),
                    )
                })
                .collect::<Vec<_>>()
        }
    };

    let backend = PgSemanticBackend::open(
        pg.pool.clone(),
        wiki_of(doc(&para2_old), "sha-v1"),
        None,
        Arc::new(FixedEmbedder),
    )
    .await
    .expect("open v1");
    search::wiki_mirror::mirror_wiki_slugs(&pg.pool, &[slug]).await;
    assert_eq!(backend.sync_index(10).await.expect("тик v1"), 1);
    let before = ctids(&pg.pool).await;
    assert_eq!(before.len(), 3, "три чанка (заголовок + два абзаца)");

    let backend = PgSemanticBackend::open(
        pg.pool.clone(),
        wiki_of(doc(&para2_new), "sha-v2"),
        None,
        Arc::new(FixedEmbedder),
    )
    .await
    .expect("open v2");
    assert_eq!(backend.sync_index(10).await.expect("тик v2"), 1);
    let after = ctids(&pg.pool).await;
    assert_eq!(after.len(), 3, "три чанка после правки");
    for idx in [0usize, 1] {
        assert_eq!(
            after[idx].1, before[idx].1,
            "неизменный чанк {idx} не переписан (ctid тот же)"
        );
        assert_eq!(after[idx].2, before[idx].2, "текст чанка {idx} цел");
    }
    assert_ne!(
        after[2].1, before[2].1,
        "изменившийся чанк переписан (новый кортеж)"
    );
    assert!(
        after[2].2.contains("переписанный про хранение"),
        "новый текст в индексе: {}",
        &after[2].2[..after[2].2.len().min(120)]
    );
    pg.cleanup().await;
}

// ——— событие полноты индекса ———

#[derive(Clone, Debug, PartialEq, Eq)]
struct IndexEvent {
    sync: bool,
    docs: u64,
    failed: u64,
}

#[derive(Clone, Default)]
struct Capture(
    Arc<Mutex<Vec<(u64, u64)>>>,
    // Слаги событий semantic.doc_failed (uwuwu#2773) в порядке прихода.
    Arc<Mutex<Vec<String>>>,
    // semantic.index_state/semantic.sync с полем failed (uwuwu#2773)
    // под отдельным спаном semantic-contract-index-state-failed.
    Arc<Mutex<Vec<IndexEvent>>>,
);
static CAPTURE: OnceLock<Capture> = OnceLock::new();

fn capture() -> &'static Capture {
    CAPTURE.get_or_init(Capture::default)
}

fn init_subscriber() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        tracing::subscriber::set_global_default(
            tracing_subscriber::registry().with(capture().clone()),
        )
        .expect("один глобальный subscriber на бинарник теста");
    });
}

fn number(debug: &str) -> Option<u64> {
    let s = debug.trim();
    let s = s
        .strip_prefix("Some(")
        .and_then(|v| v.strip_suffix(')'))
        .unwrap_or(s);
    s.parse().ok()
}

#[derive(Default)]
struct StateVisitor {
    is_state: bool,
    is_sync: bool,
    is_doc_failed: bool,
    slug: Option<String>,
    docs: Option<u64>,
    chunks: Option<u64>,
    failed: Option<u64>,
}

impl Visit for StateVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "event" {
            match value {
                "semantic.index_state" => self.is_state = true,
                "semantic.sync" => self.is_sync = true,
                "semantic.doc_failed" => self.is_doc_failed = true,
                _ => {}
            }
        }
        if field.name() == "slug" {
            self.slug = Some(value.to_string());
        }
    }
    fn record_u64(&mut self, field: &Field, value: u64) {
        match field.name() {
            "docs" => self.docs = Some(value),
            "chunks_est" => self.chunks = Some(value),
            "failed" => self.failed = Some(value),
            _ => {}
        }
    }
    fn record_i64(&mut self, field: &Field, value: i64) {
        match field.name() {
            "docs" => self.docs = Some(value as u64),
            "chunks_est" => self.chunks = Some(value as u64),
            "failed" => self.failed = Some(value as u64),
            _ => {}
        }
    }
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        let s = format!("{value:?}");
        match field.name() {
            "event" if s.contains("semantic.index_state") => self.is_state = true,
            "event" if s.contains("semantic.sync") => self.is_sync = true,
            "docs" => self.docs = number(&s),
            "chunks_est" => self.chunks = number(&s),
            "failed" => self.failed = number(&s),
            _ => {}
        }
    }
}

impl<S> Layer<S> for Capture
where
    S: tracing::Subscriber + for<'lookup> tracing_subscriber::registry::LookupSpan<'lookup>,
{
    fn on_event(&self, event: &tracing::Event<'_>, ctx: Context<'_, S>) {
        let mut visitor = StateVisitor::default();
        event.record(&mut visitor);
        // semantic.doc_failed эмитит не один тест (#2773: изоляция,
        // оба предохранителя), поэтому принимаем без спана —
        // разделение идёт по уникальному слагу в проверке каждого
        // теста; главное — его тики не текут в index_state-счёт
        // соседнего теста через общий спан.
        if visitor.is_doc_failed {
            self.1
                .lock()
                .expect("lock")
                .push(visitor.slug.unwrap_or_default());
            return;
        }
        // Зеркало `mod search;` тянет соседние тесты того же бинарника —
        // их события не должны попадать в счёт этого теста. Спан с
        // суффиксом -failed — отдельный счётчик полей failed/recovery.
        let span = ctx.event_span(event).map(|span| span.metadata().name());
        if span == Some("semantic-contract-index-state") && visitor.is_state {
            self.0
                .lock()
                .expect("lock")
                .push((visitor.docs.unwrap_or(0), visitor.chunks.unwrap_or(0)));
        }
        if span == Some("semantic-contract-index-state-failed")
            && (visitor.is_state || visitor.is_sync)
        {
            self.2.lock().expect("lock").push(IndexEvent {
                sync: visitor.is_sync,
                docs: visitor.docs.unwrap_or(0),
                failed: visitor.failed.unwrap_or(0),
            });
        }
    }
}

#[tokio::test]
async fn index_state_is_logged_on_tick_with_changes_and_absent_on_empty_tick() {
    init_subscriber();
    let before = capture().0.lock().expect("lock").len();

    let Some(pg) = pg_test("semantic-contract-index").await else {
        return;
    };
    // Три дока с разным числом длинных абзацев: каждый абзац >1200 байт
    // (кириллица в String::len — два байта на букву), чанковка режет по
    // каждому. docs=3, chunks=2+3+4=9 — пары различают таблицы doc_meta и
    // chunks, а не только существование строк.
    let paragraph = "бит ".repeat(200);
    let docs: HashMap<String, (String, String)> = (1..=3)
        .map(|i| {
            let md = format!(
                "# Пин {i}\n\n{}",
                std::iter::repeat_n(paragraph.clone(), i)
                    .collect::<Vec<_>>()
                    .join("\n\n")
            );
            (
                format!("Experience/platform/Пин полноты {i}"),
                (md, format!("sha-{i}")),
            )
        })
        .collect();
    let wiki = Arc::new(FakeWiki { docs: docs.clone() });
    let backend = PgSemanticBackend::open(pg.pool.clone(), wiki, None, Arc::new(FixedEmbedder))
        .await
        .expect("open");
    search::wiki_mirror::mirror_wiki(&pg.pool, &docs).await;

    let span = tracing::info_span!("semantic-contract-index-state");
    let _entered = span.enter();
    assert_eq!(backend.sync_index(10).await.expect("тик с изменениями"), 3);
    assert_eq!(backend.sync_index(10).await.expect("тик без изменений"), 0);
    drop(_entered);

    let events = capture().0.lock().expect("lock")[before..].to_vec();
    assert_eq!(
        events.len(),
        1,
        "событие только на тике с изменениями; пустой тик не ходит в базу за числами (uwuwu#3297), факт: {events:?}"
    );
    assert_eq!(events[0].0, 3, "docs=doc_meta");
    // chunks — оценка планировщика (reltuples), не точное число: после
    // вставок без ANALYZE она равна -1 и событие несёт None.
    let client = pg.pool.get().await.expect("client");
    let reltuples: i64 = client
        .query_one(
            "SELECT reltuples::bigint FROM pg_class WHERE oid = 'search_chunks'::regclass",
            &[],
        )
        .await
        .expect("reltuples")
        .get(0);
    let expected = reltuples.max(0) as u64;
    assert_eq!(
        events[0].1, expected,
        "chunks_est повторяет оценку планировщика: {events:?}"
    );
    pg.cleanup().await;
}

/// Холодное окно (ревью кода, Common раунда 2): пустой и частично
/// прогретый индекс отвечает честной ошибкой «index is not built» в
/// обеих секциях; после полного прогрева поиск работает.
#[tokio::test]
async fn cold_and_partial_index_answer_honestly_unavailable() {
    let Some(pg) = pg_test("cold-window").await else {
        return;
    };
    let wiki: Arc<dyn WikiRepo> = Arc::new(FakeWiki {
        docs: HashMap::from([
            (
                "Experience/platform/Холодное окно A".to_string(),
                (
                    "# A\n\nRailway деплой монолита.".to_string(),
                    "sha-a".to_string(),
                ),
            ),
            (
                "Experience/platform/Холодное окно B".to_string(),
                (
                    "# B\n\nВторой док про деплой.".to_string(),
                    "sha-b".to_string(),
                ),
            ),
        ]),
    });
    let backend = PgSemanticBackend::open(pg.pool.clone(), wiki, None, Arc::new(FixedEmbedder))
        .await
        .expect("open");
    search::wiki_mirror::mirror_wiki_slugs(
        &pg.pool,
        &[
            "Experience/platform/Холодное окно A",
            "Experience/platform/Холодное окно B",
        ],
    )
    .await;

    // Пустой индекс: обе секции — честная недоступность, не пустой список.
    let ft = backend.fulltext(&["railway".to_string()], 5).await;
    assert!(
        ft.as_ref()
            .unwrap_err()
            .to_string()
            .contains("index is not built"),
        "пустой индекс fulltext: {ft:?}"
    );
    let vs = backend.search("деплой", 5).await;
    assert!(
        vs.as_ref()
            .unwrap_err()
            .to_string()
            .contains("index is not built"),
        "пустой индекс search: {vs:?}"
    );

    // Частичный прогрев (бюджет тика 1 из 2): по-прежнему холодно.
    assert_eq!(backend.sync_index(1).await.expect("тик 1"), 1);
    let ft = backend.fulltext(&["railway".to_string()], 5).await;
    assert!(
        ft.as_ref()
            .unwrap_err()
            .to_string()
            .contains("warmup in progress"),
        "частичный прогрев fulltext: {ft:?}"
    );
    // uwuwu#3185: отказ называет непокрытый слаг, а не только счётчик
    // (какой из двух остался — зависит от порядка синка, назван должен быть он).
    let ft_text = ft.unwrap_err().to_string();
    assert!(
        ft_text.contains("Холодное окно A") || ft_text.contains("Холодное окно B"),
        "отказ называет непокрытый слаг: {ft_text}"
    );

    // Полный прогрев: обе секции работают.
    assert_eq!(backend.sync_index(10).await.expect("тик 2"), 1);
    let hits = backend
        .fulltext(&["railway".to_string()], 5)
        .await
        .expect("прогретый fulltext");
    assert!(!hits.is_empty(), "прогретый индекс находит доки");
    let hits = backend.search("деплой", 5).await.expect("прогретый search");
    assert!(!hits.is_empty(), "прогретый индекс находит доки");
    pg.cleanup().await;
}

/// Вычистка удалённого дока (ревью кода, Common раунда 3): после
/// исчезновения дока из вики тик синка вычищает его чанки и мету;
/// дайджест задачи task-N при этом сохраняется.
#[tokio::test]
async fn deleted_doc_is_pruned_from_index_but_task_digest_survives() {
    let Some(pg) = pg_test("prune-deleted").await else {
        return;
    };
    let slug = "Experience/platform/Удаляемый док";
    let wiki: Arc<dyn WikiRepo> = Arc::new(FakeWiki {
        docs: HashMap::from([(
            slug.to_string(),
            (
                "# Удалённый\n\nтекст про деплой и поиск.".to_string(),
                "sha-del".to_string(),
            ),
        )]),
    });
    let backend = PgSemanticBackend::open(pg.pool.clone(), wiki, None, Arc::new(FixedEmbedder))
        .await
        .expect("open");
    search::wiki_mirror::mirror_wiki_slugs(&pg.pool, &[slug]).await;
    assert_eq!(backend.sync_index(10).await.expect("seed sync"), 1);
    let hits = backend
        .fulltext(&["деплой".to_string()], 5)
        .await
        .expect("полнотекст до удаления");
    assert!(
        hits.iter().any(|s| s == slug),
        "док виден до удаления: {hits:?}"
    );

    // Ручной дайджест задачи в индексе (как пишет sync_issues).
    {
        let client = pg.pool.get().await.expect("client");
        let literal = format!("[{}]", vec!["0"; search_dims()].join(","));
        client
            .execute(
                "INSERT INTO search_chunks (slug, idx, text, embedding) VALUES ('task-777', 0, 'дайджест задачи', $1::text::halfvec)",
                &[&literal.as_str()],
            )
            .await
            .expect("task chunk");
        client
            .execute(
                "INSERT INTO search_meta (slug, doc_hash) VALUES ('task-777', 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb')",
                &[],
            )
            .await
            .expect("task meta");
    }

    // Вики без дока: тик синка обязан вычистить его из индекса.
    let empty_wiki: Arc<dyn WikiRepo> = Arc::new(FakeWiki {
        docs: Default::default(),
    });
    let backend2 =
        PgSemanticBackend::open(pg.pool.clone(), empty_wiki, None, Arc::new(FixedEmbedder))
            .await
            .expect("open2");
    search::wiki_mirror::mirror_wiki_slugs(&pg.pool, &[]).await;
    let changed = backend2.sync_index(10).await.expect("prune sync");
    assert!(changed >= 1, "вычистка — активность тика, факт: {changed}");

    let hits = backend2
        .fulltext(&["деплой".to_string()], 5)
        .await
        .expect("полнотекст после вычистки");
    assert!(
        !hits.iter().any(|s| s == slug),
        "удалённого дока в поиске нет: {hits:?}"
    );
    let client = pg.pool.get().await.expect("client");
    let wiki_rows: i64 = client
        .query_one("SELECT count(*) FROM search_meta WHERE slug = $1", &[&slug])
        .await
        .expect("meta count")
        .get(0);
    assert_eq!(wiki_rows, 0, "мета удалённого дока вычищена");
    let task_rows: i64 = client
        .query_one(
            "SELECT count(*) FROM search_meta WHERE slug = 'task-777'",
            &[],
        )
        .await
        .expect("task count")
        .get(0);
    assert_eq!(task_rows, 1, "дайджест задачи уцелел");
    pg.cleanup().await;
}

/// Переименование слага (uwuwu#2317, компонент 2230 — инстанс ADR-091):
/// тот же текст под новым слагом — старый слаг вычищается prune-путём
/// тем же тиком, новый индексируется, дублей в мете не остаётся.
#[tokio::test]
async fn renamed_doc_old_slug_pruned_new_slug_indexed() {
    let Some(pg) = pg_test("prune-renamed").await else {
        return;
    };
    let old_slug = "Experience/platform/Старое имя дока";
    let new_slug = "Experience/platform/Новое имя дока";
    let text = "# Документ\n\nтекст про деплой и поиск.";
    let wiki_old: Arc<dyn WikiRepo> = Arc::new(FakeWiki {
        docs: HashMap::from([(
            old_slug.to_string(),
            (text.to_string(), "sha-old".to_string()),
        )]),
    });
    let backend = PgSemanticBackend::open(pg.pool.clone(), wiki_old, None, Arc::new(FixedEmbedder))
        .await
        .expect("open");
    search::wiki_mirror::mirror_wiki_slugs(&pg.pool, &[old_slug]).await;
    assert_eq!(backend.sync_index(10).await.expect("seed sync"), 1);
    let hits = backend
        .fulltext(&["деплой".to_string()], 5)
        .await
        .expect("полнотекст до переименования");
    assert!(
        hits.iter().any(|s| s == old_slug),
        "док виден под старым слагом до переименования: {hits:?}"
    );

    // Переименование: вика отдаёт тот же текст под новым слагом.
    let wiki_new: Arc<dyn WikiRepo> = Arc::new(FakeWiki {
        docs: HashMap::from([(
            new_slug.to_string(),
            (text.to_string(), "sha-new".to_string()),
        )]),
    });
    let backend2 =
        PgSemanticBackend::open(pg.pool.clone(), wiki_new, None, Arc::new(FixedEmbedder))
            .await
            .expect("open2");
    search::wiki_mirror::mirror_wiki_slugs(&pg.pool, &[new_slug]).await;
    let changed = backend2.sync_index(10).await.expect("rename sync");
    assert!(
        changed >= 1,
        "переименование — активность тика, факт: {changed}"
    );

    let hits = backend2
        .fulltext(&["деплой".to_string()], 5)
        .await
        .expect("полнотекст после переименования");
    assert!(
        !hits.iter().any(|s| s == old_slug),
        "старого слага в поиске нет: {hits:?}"
    );
    assert!(
        hits.iter().any(|s| s == new_slug),
        "новый слаг индексируется: {hits:?}"
    );
    let client = pg.pool.get().await.expect("client");
    let old_rows: i64 = client
        .query_one(
            "SELECT count(*) FROM search_meta WHERE slug = $1",
            &[&old_slug],
        )
        .await
        .expect("meta count old")
        .get(0);
    assert_eq!(old_rows, 0, "мета старого слага вычищена");
    let new_rows: i64 = client
        .query_one(
            "SELECT count(*) FROM search_meta WHERE slug = $1",
            &[&new_slug],
        )
        .await
        .expect("meta count new")
        .get(0);
    assert_eq!(new_rows, 1, "мета нового слага на месте");
    pg.cleanup().await;
}

/// Изоляция сбоя единицы (uwuwu#2773, UC-1): эмбеддер падает только на
/// первом по порядку доке — проход Ok, остальные доки в мете тем же
/// проходом (журнал дубля: после сбойного вызова идёт успешный), сбойный
/// назван в событии semantic.doc_failed; гейт до покрытия по-прежнему
/// честно unavailable. После «починки» дубля следующий проход
/// доиндексирует сбойный док.
#[tokio::test]
async fn failing_doc_does_not_block_others_and_recovers() {
    init_subscriber();
    let failed_before = capture().1.lock().expect("lock").len();
    let Some(pg) = pg_test("failing-doc-isolation").await else {
        return;
    };
    let bad = "Experience/platform/Пин изоляции A";
    let good_b = "Experience/platform/Пин изоляции B";
    let good_c = "Experience/platform/Пин изоляции C";
    let docs: HashMap<String, (String, String)> = [
        (bad, "# A\n\nТекст про деплой альфа."),
        (good_b, "# B\n\nТекст про деплой бета."),
        (good_c, "# C\n\nТекст про деплой гамма."),
    ]
    .into_iter()
    .map(|(slug, md)| (slug.to_string(), (md.to_string(), format!("sha-{slug}"))))
    .collect();
    let wiki: Arc<dyn WikiRepo> = Arc::new(FakeWiki { docs: docs.clone() });
    let embedder = Arc::new(FlakyEmbedder::fail_slug(bad));
    let backend = PgSemanticBackend::open(pg.pool.clone(), wiki, None, embedder.clone())
        .await
        .expect("open");
    search::wiki_mirror::mirror_wiki(&pg.pool, &docs).await;

    assert_eq!(
        backend
            .sync_index(10)
            .await
            .expect("проход с одной сбойной единицей — Ok"),
        2,
        "здоровые доки проиндексированы тем же проходом"
    );

    let client = pg.pool.get().await.expect("client");
    for (slug, want) in [(good_b, 1i64), (good_c, 1), (bad, 0)] {
        let rows: i64 = client
            .query_one("SELECT count(*) FROM search_meta WHERE slug = $1", &[&slug])
            .await
            .expect("meta count")
            .get(0);
        assert_eq!(rows, want, "мета слага {slug}");
    }
    let journal = embedder.journal();
    let bad_pos = journal
        .iter()
        .position(|(slug, ok)| slug == bad && !*ok)
        .expect("сбойный вызов в журнале дубля");
    assert!(
        journal[bad_pos + 1..].iter().any(|(_, ok)| *ok),
        "после сбойного вызова проход продолжил остальные единицы: {journal:?}"
    );
    let failed = capture().1.lock().expect("lock")[failed_before..].to_vec();
    assert!(
        failed.iter().any(|slug| slug == bad),
        "semantic.doc_failed называет сбойный слаг: {failed:?}"
    );

    // Гейт не ослаблен: покрытие неполно — обе секции честно unavailable.
    let ft = backend.fulltext(&["деплой".to_string()], 5).await;
    assert!(
        ft.as_ref()
            .unwrap_err()
            .to_string()
            .contains("1 wiki docs not yet indexed"),
        "гейт держится до полного покрытия: {ft:?}"
    );

    embedder.fix();
    assert_eq!(
        backend.sync_index(10).await.expect("проход после починки"),
        1,
        "сбойный док доиндексирован следующим проходом"
    );
    let hits = backend
        .fulltext(&["деплой".to_string()], 5)
        .await
        .expect("прогретый fulltext");
    assert!(!hits.is_empty(), "после покрытия отвечает fulltext-канал");
    // Критерий приёмки № 2 плана в буквальной форме: оба канала отвечают.
    let semantic_hits = backend
        .search("деплой", 5)
        .await
        .expect("прогретый semantic-канал");
    assert!(
        !semantic_hits.is_empty(),
        "после покрытия отвечает и semantic-канал"
    );
    pg.cleanup().await;
}

/// Предохранитель подряд (uwuwu#2773): эмбеддер падает на всех единицах —
/// проход Err после ровно 3 неудачных попыток дубля.
#[tokio::test]
async fn all_failing_embedder_trips_breaker_after_three() {
    let Some(pg) = pg_test("breaker-three").await else {
        return;
    };
    let docs: HashMap<String, (String, String)> = (0..10)
        .map(|i| {
            (
                format!("Experience/platform/Пин предохранителя {i}"),
                (
                    format!("# Пин {i}\n\nТекст документа номер {i}."),
                    format!("sha-{i}"),
                ),
            )
        })
        .collect();
    let wiki: Arc<dyn WikiRepo> = Arc::new(FakeWiki { docs: docs.clone() });
    let embedder = Arc::new(FlakyEmbedder::new(FlakyMode::AlwaysFail));
    let backend = PgSemanticBackend::open(pg.pool.clone(), wiki, None, embedder.clone())
        .await
        .expect("open");
    search::wiki_mirror::mirror_wiki(&pg.pool, &docs).await;
    let err = backend
        .sync_index(100)
        .await
        .expect_err("все единицы падают — проход Err по предохранителю подряд");
    assert_eq!(
        embedder.failed_calls(),
        3,
        "предохранитель подряд срабатывает после ровно 3 попыток дубля"
    );
    assert!(
        err.to_string().contains("flaky embedder"),
        "текст Err называет последнюю ошибку: {err}"
    );
    pg.cleanup().await;
}

/// Предохранитель суммарный (uwuwu#2773): эмбеддер падает на каждой второй
/// единице (чередование с успехами подряд не даёт) — проход Err после
/// ровно 8 неудачных попыток; успешно проиндексированные до обрыва
/// единицы остались в мете (прогресс монотонный, не откат).
#[tokio::test]
async fn alternating_failures_trip_total_cap_after_eight() {
    let Some(pg) = pg_test("breaker-total").await else {
        return;
    };
    let docs: HashMap<String, (String, String)> = (0..20)
        .map(|i| {
            (
                format!("Experience/platform/Пин суммарного гарда {i}"),
                (
                    format!("# Пин {i}\n\nТекст документа номер {i}."),
                    format!("sha-{i}"),
                ),
            )
        })
        .collect();
    let wiki: Arc<dyn WikiRepo> = Arc::new(FakeWiki { docs: docs.clone() });
    let embedder = Arc::new(FlakyEmbedder::new(FlakyMode::EveryOtherFail));
    let backend = PgSemanticBackend::open(pg.pool.clone(), wiki, None, embedder.clone())
        .await
        .expect("open");
    search::wiki_mirror::mirror_wiki(&pg.pool, &docs).await;
    let err = backend
        .sync_index(100)
        .await
        .expect_err("чередующиеся неудачи — проход Err по суммарному предохранителю");
    assert_eq!(
        embedder.failed_calls(),
        8,
        "суммарный предохранитель срабатывает после ровно 8 неудач дубля"
    );
    assert!(
        err.to_string().contains("flaky embedder"),
        "текст Err называет последнюю ошибку: {err}"
    );
    let client = pg.pool.get().await.expect("client");
    let meta_rows: i64 = client
        .query_one("SELECT count(*) FROM search_meta", &[])
        .await
        .expect("meta count")
        .get(0);
    assert_eq!(
        meta_rows, 7,
        "успехи до восьмой неудачи (вызовы 2,4,…,14) остались в мете"
    );
    pg.cleanup().await;
}

/// Клауза UC-1 (uwuwu#2773, Low-1 ревью кода): Unchanged нейтрален —
/// не сбрасывает счётчик неудач подряд. Между сбоями изоляции неизменный
/// док возвращает Unchanged: три сбойных дока с ним посередине рвут проход
/// предохранителем подряд. Мутация `Unchanged => guard.on_reindexed()`
/// в петле вики оставляет проход Ok.
#[tokio::test]
async fn unchanged_unit_does_not_reset_consecutive_failures() {
    let Some(pg) = pg_test("unchanged-neutral").await else {
        return;
    };
    let a = "Experience/platform/Пин нейтральности A";
    let b = "Experience/platform/Пин нейтральности B";
    let c = "Experience/platform/Пин нейтральности C";
    let d = "Experience/platform/Пин нейтральности D";
    let seeded: HashMap<String, (String, String)> = [
        (a, "# A\n\nверсия один"),
        (b, "# B\n\nверсия один"),
        (c, "# C\n\nверсия один"),
        (d, "# D\n\nверсия один"),
    ]
    .into_iter()
    .map(|(slug, md)| (slug.to_string(), (md.to_string(), format!("sha-{slug}"))))
    .collect();
    let seed = PgSemanticBackend::open(
        pg.pool.clone(),
        Arc::new(FakeWiki { docs: seeded }),
        None,
        Arc::new(FixedEmbedder),
    )
    .await
    .expect("seed open");
    search::wiki_mirror::mirror_wiki_slugs(&pg.pool, &[a, b, c, d]).await;
    assert_eq!(seed.sync_index(10).await.expect("seed sync"), 4);

    // A, C, D изменены (эмбеддер вызывается и падает), B тот же текст —
    // sync_wiki_doc возвращает Unchanged между сбоями.
    let changed: HashMap<String, (String, String)> = [
        (a, "# A\n\nверсия два"),
        (b, "# B\n\nверсия один"),
        (c, "# C\n\nверсия два"),
        (d, "# D\n\nверсия два"),
    ]
    .into_iter()
    .map(|(slug, md)| (slug.to_string(), (md.to_string(), format!("sha-{slug}-v2"))))
    .collect();
    let embedder = Arc::new(FlakyEmbedder::fail_slugs(&[a, c, d]));
    let backend = PgSemanticBackend::open(
        pg.pool.clone(),
        Arc::new(FakeWiki { docs: changed }),
        None,
        embedder.clone(),
    )
    .await
    .expect("open");
    let err = backend
        .sync_index(10)
        .await
        .expect_err("Unchanged между сбоями не сбрасывает счётчик подряд");
    assert_eq!(
        embedder.failed_calls(),
        3,
        "предохранитель подряд после 3 неудач: нейтральный Unchanged не сбросил счётчик"
    );
    assert!(err.to_string().contains("подряд"), "текст Err: {err}");
    assert_eq!(
        embedder.journal().len(),
        3,
        "неизменный B эмбеддер не вызывает: {:?}",
        embedder.journal()
    );
    pg.cleanup().await;
}

/// Бюджет тика считается по попыткам (uwuwu#2773, Low-2 ревью кода):
/// неудавшаяся единица потребляет единицу бюджета, хоть и не входит в
/// возвращаемый changed. При бюджете 2 и двух сбойных доках A, B третий
/// здоровый C не индексируется этим проходом. Мутация `spent = changed`
/// обрабатывает C сверх бюджета и возвращает 1.
#[tokio::test]
async fn failed_attempts_consume_tick_budget() {
    let Some(pg) = pg_test("failed-budget").await else {
        return;
    };
    let a = "Experience/platform/Пин бюджета A";
    let b = "Experience/platform/Пин бюджета B";
    let c = "Experience/platform/Пин бюджета C";
    let docs: HashMap<String, (String, String)> = [
        (a, "# A\n\nсбойный текст"),
        (b, "# B\n\nсбойный текст"),
        (c, "# C\n\nздоровый текст"),
    ]
    .into_iter()
    .map(|(slug, md)| (slug.to_string(), (md.to_string(), format!("sha-{slug}"))))
    .collect();
    let embedder = Arc::new(FlakyEmbedder::fail_slugs(&[a, b]));
    let backend = PgSemanticBackend::open(
        pg.pool.clone(),
        Arc::new(FakeWiki { docs: docs.clone() }),
        None,
        embedder.clone(),
    )
    .await
    .expect("open");
    search::wiki_mirror::mirror_wiki(&pg.pool, &docs).await;
    assert_eq!(
        backend
            .sync_index(2)
            .await
            .expect("проход с двумя неудачами — Ok"),
        0,
        "changed не включает неудавшиеся попытки"
    );
    assert_eq!(embedder.failed_calls(), 2, "две сбойные попытки");
    let journal = embedder.journal();
    assert!(
        !journal.iter().any(|(slug, _)| slug == c),
        "здоровый C ждёт следующего тика: бюджет потрачен неудачами A и B: {journal:?}"
    );
    let client = pg.pool.get().await.expect("client");
    let c_rows: i64 = client
        .query_one("SELECT count(*) FROM search_meta WHERE slug = $1", &[&c])
        .await
        .expect("meta count")
        .get(0);
    assert_eq!(c_rows, 0, "меты здорового C нет в этом проходе");
    pg.cleanup().await;
}

/// Поля failed событий (uwuwu#2773, Low-3 ревью кода): semantic.index_state
/// и semantic.sync несут число неудавшихся единиц; sync эмитится и при
/// changed = 0, если failed > 0 (пустой успех с неудачами не молчит).
/// Мутация `if changed > 0 {` и удаление поля failed красят этот пин.
#[tokio::test]
async fn failed_units_are_logged_in_index_state_and_sync() {
    init_subscriber();
    let before = capture().2.lock().expect("lock").len();
    let Some(pg) = pg_test("failed-fields").await else {
        return;
    };
    let slug = "Experience/platform/Пин событий failed";
    let docs = HashMap::from([(
        slug.to_string(),
        ("# Пин\n\nТекст документа.".to_string(), "sha-x".to_string()),
    )]);
    let embedder = Arc::new(FlakyEmbedder::new(FlakyMode::AlwaysFail));
    let backend = PgSemanticBackend::open(
        pg.pool.clone(),
        Arc::new(FakeWiki { docs: docs.clone() }),
        None,
        embedder.clone(),
    )
    .await
    .expect("open");
    search::wiki_mirror::mirror_wiki(&pg.pool, &docs).await;
    let span = tracing::info_span!("semantic-contract-index-state-failed");
    let _entered = span.enter();
    assert_eq!(
        backend
            .sync_index(10)
            .await
            .expect("одна сбойная единица — проход Ok"),
        0,
        "changed=0 при одной неудаче"
    );
    drop(_entered);
    assert_eq!(embedder.failed_calls(), 1, "одна неудавшаяся попытка");
    let events = capture().2.lock().expect("lock")[before..].to_vec();
    assert_eq!(
        events,
        vec![
            IndexEvent {
                sync: false,
                docs: 0,
                failed: 1,
            },
            IndexEvent {
                sync: true,
                docs: 0,
                failed: 1,
            },
        ],
        "index_state и sync несут failed=1; sync эмитится при changed=0, failed>0: {events:?}"
    );
    pg.cleanup().await;
}
