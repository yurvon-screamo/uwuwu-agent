//! Контракт индексации комментариев задач (uwuwu#2367): слаг
//! task-<номер>-c<id>, находка fulltext, идемпотентность второго
//! синка, бюджет дробит корпус, prune щадит комментарии.

#[allow(dead_code)]
mod board;
#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;
mod search;

use std::collections::HashMap;
use std::fmt::Debug;
use std::sync::{Arc, Mutex, Once, OnceLock};

use tracing::field::{Field, Visit};
use tracing_subscriber::layer::{Context, Layer};
use tracing_subscriber::prelude::*;

use async_trait::async_trait;
use deadpool_postgres::Pool;
use search::pg_backend::PgSemanticBackend;
use search::semantic::Embedder;
use search::support::{pg_test, FakeWiki, FixedEmbedder, FlakyEmbedder};
use uwuwu_usecase::{
    IssueCommentDigest, IssueDigest, IssueIndexSource, IssueStamp, SemanticBackend, TaskBoardRepo,
    UsecaseResult, WikiRepo,
};

/// Фейковый источник: pending — комментарии без слага в search_meta
/// (та же семантика, что PG-запрос источника), новейшие первыми;
/// recent_issues — дайджесты без слага task-<номер> в search_meta.
struct FakeComments {
    pool: Pool,
    comments: Vec<IssueCommentDigest>,
    digests: Vec<IssueDigest>,
}

fn digest(comment_id: i64, body: &str) -> IssueCommentDigest {
    IssueCommentDigest {
        comment_id,
        number: 777,
        actor_kind: "owner".to_string(),
        actor_ref: None,
        created_day: "2026-12-12".to_string(),
        body: body.to_string(),
    }
}

#[async_trait]
impl IssueIndexSource for FakeComments {
    /// Метки фиктивного источника: updated_at — константа эпохи (тела
    /// фейка не меняются, кэш дайджестов после первого чтения пропускает).
    async fn recent_issue_stamps(&self, _limit: usize) -> UsecaseResult<Vec<IssueStamp>> {
        Ok(self
            .digests
            .iter()
            .map(|d| IssueStamp {
                number: d.number,
                updated_at_us: 1_000,
            })
            .collect())
    }

    async fn recent_issues(
        &self,
        _limit: usize,
        numbers: &[u64],
    ) -> UsecaseResult<Vec<IssueDigest>> {
        let client = self.pool.get().await.expect("client");
        let rows = client
            .query("SELECT slug FROM search_meta", &[])
            .await
            .expect("slugs");
        let known: std::collections::HashSet<String> =
            rows.iter().map(|r| r.get::<_, String>(0)).collect();
        Ok(self
            .digests
            .iter()
            .filter(|d| {
                numbers.contains(&d.number) && !known.contains(&format!("task-{}", d.number))
            })
            .cloned()
            .collect())
    }

    async fn pending_issue_comments(&self, limit: usize) -> UsecaseResult<Vec<IssueCommentDigest>> {
        let client = self.pool.get().await.expect("client");
        let rows = client
            .query("SELECT slug FROM search_meta", &[])
            .await
            .expect("slugs");
        let known: std::collections::HashSet<String> =
            rows.iter().map(|r| r.get::<_, String>(0)).collect();
        let mut pending: Vec<IssueCommentDigest> = self
            .comments
            .iter()
            .filter(|c| !known.contains(&format!("task-{}-c{}", c.number, c.comment_id)))
            .cloned()
            .collect();
        pending.sort_by_key(|c| std::cmp::Reverse(c.comment_id));
        pending.truncate(limit);
        Ok(pending)
    }
}

// ——— захват события semantic.index_state (паттерн semantic_contract) ———

#[derive(Clone, Default)]
struct CommentsCapture(
    Arc<Mutex<Vec<CommentsState>>>,
    // Слаги semantic.doc_failed (uwuwu#2773) петель дайджестов/комментариев.
    Arc<Mutex<Vec<String>>>,
);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct CommentsState {
    docs: Option<i64>,
    chunks: Option<i64>,
    comments: Option<i64>,
}

static COMMENTS_CAPTURE: OnceLock<CommentsCapture> = OnceLock::new();

fn comments_capture() -> &'static CommentsCapture {
    COMMENTS_CAPTURE.get_or_init(CommentsCapture::default)
}

fn init_comments_subscriber() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        tracing::subscriber::set_global_default(
            tracing_subscriber::registry().with(comments_capture().clone()),
        )
        .expect("один глобальный subscriber на бинарник теста");
    });
}

fn some_number(debug: &str) -> Option<i64> {
    let s = debug.trim();
    let s = s
        .strip_prefix("Some(")
        .and_then(|v| v.strip_suffix(')'))
        .unwrap_or(s);
    s.parse().ok()
}

#[derive(Default)]
struct CommentsVisitor {
    is_state: bool,
    is_doc_failed: bool,
    slug: Option<String>,
    docs: Option<i64>,
    chunks: Option<i64>,
    comments: Option<i64>,
}

impl CommentsVisitor {
    fn set(&mut self, name: &str, value: i64) {
        match name {
            "docs" => self.docs = Some(value),
            "chunks_est" => self.chunks = Some(value),
            "comments" => self.comments = Some(value),
            _ => {}
        }
    }
}

impl Visit for CommentsVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "event" && value == "semantic.index_state" {
            self.is_state = true;
        }
        if field.name() == "event" && value == "semantic.doc_failed" {
            self.is_doc_failed = true;
        }
        if field.name() == "slug" {
            self.slug = Some(value.to_string());
        }
    }
    fn record_u64(&mut self, field: &Field, value: u64) {
        self.set(field.name(), value as i64);
    }
    fn record_i64(&mut self, field: &Field, value: i64) {
        self.set(field.name(), value);
    }
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        let s = format!("{value:?}");
        match field.name() {
            "event" if s.contains("semantic.index_state") => self.is_state = true,
            "docs" | "chunks_est" | "comments" => {
                if let Some(n) = some_number(&s) {
                    self.set(field.name(), n);
                }
            }
            _ => {}
        }
    }
}

impl<S> Layer<S> for CommentsCapture
where
    S: tracing::Subscriber + for<'lookup> tracing_subscriber::registry::LookupSpan<'lookup>,
{
    fn on_event(&self, event: &tracing::Event<'_>, ctx: Context<'_, S>) {
        let mut visitor = CommentsVisitor::default();
        event.record(&mut visitor);
        // semantic.doc_failed принимаем без спана: другие тесты бинарника
        // эмитят его параллельно, разделение идёт по уникальному слагу
        // в проверке каждого теста (паттерн semantic_contract).
        if visitor.is_doc_failed {
            self.1
                .lock()
                .expect("lock")
                .push(visitor.slug.unwrap_or_default());
            return;
        }
        // Только события внутри спана этого теста: соседние тесты
        // бинарника гоняются параллельно и их тики не наши.
        if !ctx
            .event_span(event)
            .is_some_and(|span| span.metadata().name() == "semantic-comments-index-state")
        {
            return;
        }
        if visitor.is_state {
            self.0.lock().expect("lock").push(CommentsState {
                docs: visitor.docs,
                chunks: visitor.chunks,
                comments: visitor.comments,
            });
        }
    }
}

#[tokio::test]
async fn comments_indexed_findable_and_idempotent() {
    let Some(pg) = pg_test("comments-basic").await else {
        return;
    };
    let comments = vec![
        digest(11, "Решение владельца: зефиркрипт принят в работу."),
        digest(12, "Второй комментарий про другой предмет."),
    ];
    let b = open_backend(pg.pool.clone(), comments).await;
    init_comments_subscriber();
    let before = comments_capture().0.lock().expect("lock").len();
    let span = tracing::info_span!("semantic-comments-index-state");
    let _entered = span.enter();
    assert_eq!(b.sync_index(10).await.expect("тик 1"), 2);
    let hits = b
        .fulltext(&["зефиркрипт".to_string()], 5)
        .await
        .expect("fulltext");
    assert_eq!(
        hits,
        vec!["task-777-c11".to_string()],
        "находится сам комментарий"
    );
    // Semantic-секция тем же слагом (Low ревью кода): чанки комментария
    // идут общим reindex, но регресс именно в semantic-выдаче комментариев
    // обязан ловиться здесь, а не только на вики-слагах.
    let semantic = b
        .search("зефиркрипт принят в работу", 5)
        .await
        .expect("semantic search");
    assert!(
        semantic.iter().any(|(_, slug)| slug == "task-777-c11"),
        "semantic находит слаг комментария: {semantic:?}"
    );
    let client = pg.pool.get().await.expect("client");
    let text: String = client
        .query_one(
            "SELECT text FROM search_chunks WHERE slug = 'task-777-c11' ORDER BY idx LIMIT 1",
            &[],
        )
        .await
        .expect("chunk")
        .get(0);
    assert!(
        text.starts_with("#777 · комментарий 11 · owner · 2026-12-12\n\n"),
        "шапка в первом чанке: {text:?}"
    );
    assert_eq!(b.sync_index(10).await.expect("тик 2"), 0, "идемпотентность");
    drop(_entered);
    // Пин поля comments настоящего события semantic.index_state:
    // значение берётся из события, эмитированного продом при тиках
    // выше, — дрейф продовой регулярки подсчёта или потеря поля из
    // события роняют этот ассерт (пост-деплойная проба добора корпуса
    // не ослепнет молча; ошибка продового запроса глотается в None).
    let events = comments_capture().0.lock().expect("lock")[before..].to_vec();
    assert_eq!(
        events.len(),
        1,
        "событие только на тике с изменениями, пустой тик не эмитит (uwuwu#3297), факт: {events:?}"
    );
    assert_eq!(
        events[0].comments,
        Some(2),
        "comments настоящего события после индексации двух комментариев: {events:?}"
    );
    assert_eq!(events[0].docs, Some(2), "docs того же события: {events:?}");
    pg.cleanup().await;
}

#[tokio::test]
async fn budget_splits_comment_corpus_newest_first() {
    let Some(pg) = pg_test("comments-budget").await else {
        return;
    };
    let comments = vec![
        digest(21, "старый зефиркрипт"),
        digest(22, "средний комментарий"),
        digest(23, "свежий зефиркрипт"),
    ];
    let b = open_backend(pg.pool.clone(), comments).await;
    assert_eq!(b.sync_index(2).await.expect("тик 1"), 2);
    let hits = b
        .fulltext(&["зефиркрипт".to_string()], 5)
        .await
        .expect("fulltext после тика 1");
    assert_eq!(
        hits,
        vec!["task-777-c23".to_string()],
        "свежий дотянулся первым тиком, старый ещё ждёт: {hits:?}"
    );
    assert_eq!(b.sync_index(2).await.expect("тик 2"), 1);
    assert_eq!(b.sync_index(2).await.expect("тик 3"), 0);
    pg.cleanup().await;
}

#[tokio::test]
async fn prune_spares_comment_slugs_but_not_malformed() {
    let Some(pg) = pg_test("comments-prune").await else {
        return;
    };
    let b = open_backend(pg.pool.clone(), vec![digest(31, "комментарий")]).await;
    assert_eq!(b.sync_index(10).await.expect("seed"), 1);
    // Битый слаг рядом — прежний prune его сносит, комментарий щадит.
    let client = pg.pool.get().await.expect("client");
    client
        .execute(
            "INSERT INTO search_meta (slug, doc_hash) VALUES ('task-777-x31', 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb')",
            &[],
        )
        .await
        .expect("malformed meta");
    assert_eq!(b.sync_index(10).await.expect("prune tick"), 1);
    let kept: i64 = client
        .query_one(
            "SELECT count(*) FROM search_meta WHERE slug = 'task-777-c31'",
            &[],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(kept, 1, "слаг комментария пережил prune при пустой вики");
    let gone: i64 = client
        .query_one(
            "SELECT count(*) FROM search_meta WHERE slug = 'task-777-x31'",
            &[],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(gone, 0, "битая форма вычищена");
    pg.cleanup().await;
}

#[tokio::test]
async fn long_comment_tail_beyond_comment_chars_is_not_indexed() {
    let Some(pg) = pg_test("comments-long").await else {
        return;
    };
    // Контракт #2612 (прежний пин #2367 «хвост целиком» отменён словом
    // владельца): тело комментария в индексе режется до comment_chars
    // символов. Маркер дальше лимита поиском не находится, суммарный
    // текст чанков ограничен шапкой плюс лимитом.
    let filler = "Заполнительная строка про обычные вещи и служебные детали \
                  внутри длинного вердикта по обычному поводу. "
        .repeat(3);
    let mut paragraphs: Vec<String> = (0..15).map(|_| filler.clone()).collect();
    paragraphs.push("Финальный абзац вердикта: хвостзефир стоит в самом конце.".to_string());
    let body = paragraphs.join("\n\n");
    let header_chars = "#777 · комментарий 41 · owner · 2026-12-12\n\n"
        .chars()
        .count();
    let marker_char = header_chars
        + body[..body.find("хвостзефир").expect("маркер в теле")]
            .chars()
            .count();
    let limit = uwuwu_usecase::runtime_values::comment_chars();
    assert!(
        marker_char > header_chars + limit,
        "маркер за пределами лимита комментария: позиция {marker_char} при лимите {limit}"
    );
    let b = open_backend(pg.pool.clone(), vec![digest(41, &body)]).await;
    assert_eq!(b.sync_index(10).await.expect("тик"), 1);
    let client = pg.pool.get().await.expect("client");
    let indexed_chars: i64 = client
        .query_one(
            "SELECT coalesce(sum(char_length(text)), 0) FROM search_chunks WHERE slug = 'task-777-c41'",
            &[],
        )
        .await
        .expect("indexed chars")
        .get(0);
    assert!(
        indexed_chars <= (header_chars + limit + 16) as i64,
        "текст в индексе ограничен лимитом: {indexed_chars} при лимите {limit}"
    );
    let hits = b
        .fulltext(&["хвостзефир".to_string()], 5)
        .await
        .expect("fulltext хвоста");
    assert!(
        hits.is_empty(),
        "хвост за лимитом поиском не находится: {hits:?}"
    );
    pg.cleanup().await;
}

#[tokio::test]
async fn budget_spent_on_prune_defers_comments_to_next_tick() {
    let Some(pg) = pg_test("comments-prune-budget").await else {
        return;
    };
    let b = open_backend(
        pg.pool.clone(),
        vec![digest(51, "Комментарий про абрикосовыймаркер второй раз.")],
    )
    .await;
    // Чужие слаги в индексе: prune не ограничен бюджетом и за тик
    // сносит оба — changed (2) превышает бюджет тика (1), остаток
    // для комментариев обязан считаться saturating-вычитанием.
    let client = pg.pool.get().await.expect("client");
    for slug in ["wiki/stale-doc", "wiki/stale-doc-2"] {
        client
            .execute(
                "INSERT INTO search_meta (slug, doc_hash) VALUES ($1, 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb')",
                &[&slug],
            )
            .await
            .expect("stale meta");
    }
    assert_eq!(
        b.sync_index(1).await.expect("тик 1"),
        2,
        "prune вынес changed сверх бюджета тика"
    );
    let hits = b
        .fulltext(&["абрикосовыймаркер".to_string()], 5)
        .await
        .expect("fulltext после тика 1");
    assert!(
        hits.is_empty(),
        "комментарий ждёт следующего тика: {hits:?}"
    );
    assert_eq!(
        b.sync_index(1).await.expect("тик 2"),
        1,
        "комментарий дотянут"
    );
    let hits = b
        .fulltext(&["абрикосовыймаркер".to_string()], 5)
        .await
        .expect("fulltext после тика 2");
    assert_eq!(hits, vec!["task-777-c51".to_string()]);
    pg.cleanup().await;
}

#[tokio::test]
async fn real_board_comment_reaches_search_and_leaves_pending() {
    let Some((board, pool, dbname, admin)) = board::pg_board("comments-join").await else {
        return;
    };
    let n = board
        .create_issue(
            "Задачи uwuwu",
            "uwuwu",
            "Задача для стыка поиска",
            "Тело задачи для стыка.",
            Some("Feature"),
        )
        .await
        .expect("create");
    let posted = board
        .post_comment(n, "Решение стыка: грушевыймаркер принят.")
        .await
        .expect("post comment");
    let cid = posted.database_id.expect("comment id") as i64;
    let source: Arc<dyn IssueIndexSource> = Arc::new(board);
    let wiki: Arc<dyn WikiRepo> = Arc::new(FakeWiki {
        docs: HashMap::new(),
    });
    let b = PgSemanticBackend::open(
        pool.clone(),
        wiki,
        Some(source.clone()),
        Arc::new(FixedEmbedder),
    )
    .await
    .expect("open");
    assert_eq!(
        b.sync_index(10).await.expect("тик"),
        2,
        "тело задачи и комментарий"
    );
    let slug = format!("task-{n}-c{cid}");
    let hits = b
        .fulltext(&["грушевыймаркер".to_string()], 5)
        .await
        .expect("fulltext стыка");
    assert_eq!(
        hits,
        vec![slug.clone()],
        "настоящий комментарий найден слагом"
    );
    let pending = source.pending_issue_comments(10).await.expect("pending");
    assert!(
        pending.iter().all(|c| c.comment_id != cid),
        "после синка комментарий не висит в pending: {pending:?}"
    );
    drop(b);
    drop(source);
    board::cleanup(pool, dbname, admin).await;
}

async fn open_backend(pool: Pool, comments: Vec<IssueCommentDigest>) -> PgSemanticBackend {
    open_backend_with(pool, comments, Vec::new(), Arc::new(FixedEmbedder)).await
}

async fn open_backend_with(
    pool: Pool,
    comments: Vec<IssueCommentDigest>,
    digests: Vec<IssueDigest>,
    embeddings: Arc<dyn Embedder>,
) -> PgSemanticBackend {
    let wiki: Arc<dyn WikiRepo> = Arc::new(FakeWiki {
        docs: HashMap::new(),
    });
    let source: Arc<dyn IssueIndexSource> = Arc::new(FakeComments {
        pool: pool.clone(),
        comments,
        digests,
    });
    PgSemanticBackend::open(pool, wiki, Some(source), embeddings)
        .await
        .expect("open")
}

/// Изоляция сбоя единицы в петле комментариев (uwuwu#2773): эмбеддер
/// падает только на одном комментарии из трёх — проход Ok, здоровые в
/// индексе тем же проходом, сбойный повторяется следующим проходом после
/// «починки» дубля.
#[tokio::test]
async fn failing_comment_does_not_block_others() {
    init_comments_subscriber();
    let failed_before = comments_capture().1.lock().expect("lock").len();
    let Some(pg) = pg_test("comments-failing").await else {
        return;
    };
    let comments = vec![
        digest(61, "первый здоровый комментарий про зефир"),
        digest(62, "сбойный комментарий про зефир"),
        digest(63, "второй здоровый комментарий про зефир"),
    ];
    let embedder = Arc::new(FlakyEmbedder::fail_slug("task-777-c62"));
    let b = open_backend_with(pg.pool.clone(), comments, Vec::new(), embedder.clone()).await;
    assert_eq!(
        b.sync_index(10)
            .await
            .expect("проход с одним сбойным комментарием — Ok"),
        2,
        "здоровые комментарии проиндексированы тем же проходом"
    );
    let failed = comments_capture().1.lock().expect("lock")[failed_before..].to_vec();
    assert!(
        failed.iter().any(|slug| slug == "task-777-c62"),
        "semantic.doc_failed называет сбойный комментарий: {failed:?}"
    );
    let client = pg.pool.get().await.expect("client");
    for (slug, want) in [
        ("task-777-c61", 1i64),
        ("task-777-c63", 1),
        ("task-777-c62", 0),
    ] {
        let rows: i64 = client
            .query_one("SELECT count(*) FROM search_meta WHERE slug = $1", &[&slug])
            .await
            .expect("meta count")
            .get(0);
        assert_eq!(rows, want, "мета слага {slug}");
    }
    embedder.fix();
    assert_eq!(
        b.sync_index(10).await.expect("повтор после починки"),
        1,
        "сбойный комментарий доиндексирован следующим проходом"
    );
    let rows: i64 = client
        .query_one(
            "SELECT count(*) FROM search_meta WHERE slug = 'task-777-c62'",
            &[],
        )
        .await
        .expect("meta count")
        .get(0);
    assert_eq!(rows, 1, "мета сбойного комментария на месте после повтора");
    pg.cleanup().await;
}

fn issue_digest(number: u64, title: &str, body: &str) -> IssueDigest {
    IssueDigest {
        number,
        title: title.to_string(),
        body: body.to_string(),
    }
}

/// Изоляция сбоя единицы в петле дайджестов (uwuwu#2773, Common ревью
/// кода раунда 1): эмбеддер падает только на среднем дайджесте из трёх —
/// проход Ok, здоровые дайджесты в мете тем же проходом, сбойный
/// повторяется следующим проходом после «починки» дубля. Возврат этой
/// петли к прежнему «?» (Err вверх) красит этот тест.
#[tokio::test]
async fn failing_digest_does_not_block_others() {
    init_comments_subscriber();
    let failed_before = comments_capture().1.lock().expect("lock").len();
    let Some(pg) = pg_test("digest-failing").await else {
        return;
    };
    let digests = vec![
        issue_digest(801, "Первый дайджест", "текст первого дайджеста про зефир"),
        issue_digest(
            802,
            "Сбойный дайджест",
            "текст сбойного дайджеста про зефир",
        ),
        issue_digest(803, "Третий дайджест", "текст третьего дайджеста про зефир"),
    ];
    let embedder = Arc::new(FlakyEmbedder::fail_slug("task-802"));
    let b = open_backend_with(pg.pool.clone(), Vec::new(), digests, embedder.clone()).await;
    assert_eq!(
        b.sync_index(10)
            .await
            .expect("проход с одним сбойным дайджестом — Ok"),
        2,
        "здоровые дайджесты проиндексированы тем же проходом"
    );
    let failed = comments_capture().1.lock().expect("lock")[failed_before..].to_vec();
    assert!(
        failed.iter().any(|slug| slug == "task-802"),
        "semantic.doc_failed называет сбойный дайджест: {failed:?}"
    );
    let client = pg.pool.get().await.expect("client");
    for (slug, want) in [("task-801", 1i64), ("task-803", 1), ("task-802", 0)] {
        let rows: i64 = client
            .query_one("SELECT count(*) FROM search_meta WHERE slug = $1", &[&slug])
            .await
            .expect("meta count")
            .get(0);
        assert_eq!(rows, want, "мета слага {slug}");
    }
    embedder.fix();
    assert_eq!(
        b.sync_index(10).await.expect("повтор после починки"),
        1,
        "сбойный дайджест доиндексирован следующим проходом"
    );
    let rows: i64 = client
        .query_one(
            "SELECT count(*) FROM search_meta WHERE slug = 'task-802'",
            &[],
        )
        .await
        .expect("meta count")
        .get(0);
    assert_eq!(rows, 1, "мета сбойного дайджеста на месте после повтора");
    pg.cleanup().await;
}

/// Бюджет по попыткам в лимите комментариев (uwuwu#2773, Low-2 ревью кода):
/// неудавшийся дайджест потребляет попытку бюджета, и остаток
/// `pending_issue_comments` его вычитает. При бюджете 2 один сбойный
/// дайджест оставляет лимит комментариев 1: свежий c72 входит, старый c71
/// ждёт следующего тика. Мутация `spent = changed` возвращает старому
/// комментарию место в том же проходе.
#[tokio::test]
async fn failed_digest_consumes_budget_before_comment_limit() {
    let Some(pg) = pg_test("comments-budget-failed-limit").await else {
        return;
    };
    let comments = vec![
        digest(71, "старый комментарий про зефир"),
        digest(72, "свежий комментарий про зефир"),
    ];
    let digests = vec![issue_digest(
        902,
        "Сбойный дайджест",
        "текст сбойного дайджеста про зефир",
    )];
    let embedder = Arc::new(FlakyEmbedder::fail_slug("task-902"));
    let b = open_backend_with(pg.pool.clone(), comments, digests, embedder.clone()).await;
    assert_eq!(
        b.sync_index(2)
            .await
            .expect("проход с одним сбойным дайджестом — Ok"),
        1,
        "бюджет 2: неудавшийся дайджест потратил попытку, комментарий остался один"
    );
    assert_eq!(embedder.failed_calls(), 1, "ровно одна неудавшаяся попытка");
    let client = pg.pool.get().await.expect("client");
    for (slug, want) in [("task-777-c72", 1i64), ("task-777-c71", 0), ("task-902", 0)] {
        let rows: i64 = client
            .query_one("SELECT count(*) FROM search_meta WHERE slug = $1", &[&slug])
            .await
            .expect("meta count")
            .get(0);
        assert_eq!(rows, want, "мета слага {slug}");
    }
    pg.cleanup().await;
}
