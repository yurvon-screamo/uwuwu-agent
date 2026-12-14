//! Общие стабы тест-фикстур поверхности MCP (tools_tests, tools_pins_tests):
//! вики/сессии/state в армах диспетчера не участвуют — no-op-реализации
//! поверх MemoryHub-носителя задач. Раньше дублировались байт-в-байт в
//! обоих тест-файлах (identical-code smell, раунд #1256).

use crate::api::ui::UiState;
use async_trait::async_trait;
use axum::body::Body;
use axum::extract::Path;
use axum::http::{header, HeaderMap, Method, Request, StatusCode, Uri};
use axum::response::Response;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;
use uwuwu_domain::{Slot, Status};
use uwuwu_usecase::{
    AgentSessionGateway, Clock, CronUseCase, DreamerMark, Liveness, SecretsUseCase, SessionInfo,
    SessionRouter, SessionSpec, TaskView, TaskWriteUseCase, TickStateStore, UsecaseResult,
    WikiRepo,
};

/// [blob] presign_ttl_secs живого носителя (uwuwu#1798).
pub(crate) const PRESIGN_TTL_SECS: u64 = 7 * 24 * 60 * 60;

/// Фикстур лимитов blob — значения `[blob]` живого носителя (uwuwu#1798).
pub(crate) fn blob_limits() -> uwuwu_usecase::BlobLimits {
    uwuwu_usecase::BlobLimits {
        max_bytes: 20 * 1024 * 1024,
        presign_ttl_secs: PRESIGN_TTL_SECS,
        presign_put_ttl_secs: 5 * 60,
        attachment_max_bytes: 100 * 1024 * 1024,
        attachment_gc_ttl_secs: 604_800,
    }
}

/// Памятный носитель секретов (#1892): фикстура проводных тестов
/// `secret_*` — те же проекты, что у стенда плана (два конвейерных + бакет).
#[derive(Default)]
pub(crate) struct MemSecretStore {
    data: Mutex<HashMap<(String, String), String>>,
    meta: Mutex<HashMap<(String, String), String>>,
}

#[async_trait]
impl uwuwu_usecase::SecretStore for MemSecretStore {
    async fn put(
        &self,
        project: &str,
        key: &uwuwu_domain::SecretKey,
        value: &uwuwu_domain::SecretValue,
    ) -> UsecaseResult<bool> {
        let mut map = self.data.lock().expect("mem secret lock");
        let id = (project.to_string(), key.as_str().to_string());
        let existed = map.contains_key(&id);
        map.insert(id, value.as_str().to_string());
        Ok(existed)
    }
    async fn get(
        &self,
        project: &str,
        key: &uwuwu_domain::SecretKey,
    ) -> UsecaseResult<Option<uwuwu_domain::SecretValue>> {
        let map = self.data.lock().expect("mem secret lock");
        Ok(map
            .get(&(project.to_string(), key.as_str().to_string()))
            .map(|v| uwuwu_domain::SecretValue::new(v.clone())))
    }
    async fn delete(&self, project: &str, key: &uwuwu_domain::SecretKey) -> UsecaseResult<bool> {
        let mut map = self.data.lock().expect("mem secret lock");
        let removed = map
            .remove(&(project.to_string(), key.as_str().to_string()))
            .is_some();
        self.meta
            .lock()
            .expect("mem secret lock")
            .remove(&(project.to_string(), key.as_str().to_string()));
        Ok(removed)
    }
    async fn list_entries(&self, project: &str) -> UsecaseResult<Vec<uwuwu_domain::SecretEntry>> {
        let descriptions: Vec<(String, Option<String>)> = self
            .list_keys(project)
            .await?
            .into_iter()
            .map(|k| {
                let d = self
                    .meta
                    .lock()
                    .expect("mem secret lock")
                    .get(&(project.to_string(), k.as_str().to_string()))
                    .cloned();
                (k.as_str().to_string(), d)
            })
            .collect();
        let mut out: Vec<uwuwu_domain::SecretEntry> = descriptions
            .into_iter()
            .filter_map(|(k, description)| {
                uwuwu_domain::SecretKey::parse(&k)
                    .map(|key| uwuwu_domain::SecretEntry { key, description })
            })
            .collect();
        out.sort();
        Ok(out)
    }
    async fn put_entry(
        &self,
        project: &str,
        key: &uwuwu_domain::SecretKey,
        value: Option<&uwuwu_domain::SecretValue>,
        description: Option<&str>,
    ) -> UsecaseResult<bool> {
        let id = (project.to_string(), key.as_str().to_string());
        let existed = self.data.lock().expect("mem secret lock").contains_key(&id);
        if let Some(v) = value {
            self.data
                .lock()
                .expect("mem secret lock")
                .insert(id.clone(), v.as_str().to_string());
        }
        if let Some(d) = description {
            let mut meta = self.meta.lock().expect("mem secret lock");
            let trimmed = d.trim();
            if trimmed.is_empty() {
                meta.remove(&id);
            } else {
                meta.insert(id, trimmed.to_string());
            }
        }
        Ok(existed)
    }
    async fn list_keys(&self, project: &str) -> UsecaseResult<Vec<uwuwu_domain::SecretKey>> {
        let map = self.data.lock().expect("mem secret lock");
        let mut keys: Vec<uwuwu_domain::SecretKey> = map
            .keys()
            .filter(|(p, _)| p == project)
            .filter_map(|(_, k)| uwuwu_domain::SecretKey::parse(k))
            .collect();
        keys.sort();
        Ok(keys)
    }
    async fn values_snapshot(&self) -> UsecaseResult<Vec<uwuwu_domain::SecretValue>> {
        let map = self.data.lock().expect("mem secret lock");
        Ok(map
            .values()
            .map(|v| uwuwu_domain::SecretValue::new(v.clone()))
            .collect())
    }
}

/// Фикстура юзкейса секретов для проводных тестов (#1892).
pub(crate) fn secrets_usecase() -> Arc<uwuwu_usecase::SecretsUseCase> {
    Arc::new(uwuwu_usecase::SecretsUseCase::ready(
        Arc::new(MemSecretStore::default()),
        vec!["uwuwu".to_string(), "origa".to_string(), "ckii".to_string()],
    ))
}

/// Фикстур карт моделей (uwuwu#2312): делегирует единственной точке
/// крейта usecase — локальной копии живой раскладки здесь больше нет.
pub(crate) fn models_fixture() -> uwuwu_usecase::SpawnModels {
    uwuwu_usecase::spawn_models::models_fixture()
}

use crate::clock::SystemClock;
use crate::mockhub::MemoryHub;

use super::tools::ToolHub;

/// Вики в пробах диспетчера не читается: доков нет.
pub(crate) struct StubWiki;

/// Blob-канал в пробах диспетчера: memory-стор (#1292) — полный путь
/// place→presign без S3, как прод-контур, но без сети.
pub(crate) fn blob_usecase() -> Arc<uwuwu_usecase::BlobUseCase> {
    Arc::new(uwuwu_usecase::BlobUseCase::ready(
        Arc::new(crate::s3::MemoryBlobStore::default()),
        blob_limits(),
    ))
}

/// OAuth-фикстура wire-проб (#2318 S2): настоящий гейт из стенда
/// oauth-тестов + access-токен, выданный полным флоу (DCR → login →
/// consent → token). Возвращает (гейт, токен, гард каталога стенда —
/// держать живым до конца теста).
pub(crate) async fn oauth_gate_and_token() -> (
    Arc<crate::api::OauthGate>,
    String,
    crate::api::oauth::support::TmpDir,
) {
    let (router, gate, _clock, dir) = crate::api::oauth::support::stand().await;
    let issued = crate::api::oauth::support::full_token(
        &router,
        "http://127.0.0.1:8099/cb",
        Some("mcp:tools"),
    )
    .await;
    (gate, issued.access, dir)
}

/// Общий JSON-RPC `tools/call` через MCP-роутер (#1256, ревью тестов #1537):
/// один провод на все wire-пробы вместо копий в mcp.rs и tools_tests.rs.
pub(crate) async fn call_tool_wire(
    app: &axum::Router,
    name: &str,
    args: Value,
    token: &str,
) -> (StatusCode, Value) {
    let payload = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": name, "arguments": args }
    });
    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method(axum::http::Method::POST)
                .uri("/mcp")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(axum::body::Body::from(payload.to_string()))
                .expect("request ok"),
        )
        .await
        .expect("service ok");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), super::mcp::BODY_LIMIT_BYTES)
        .await
        .expect("body ok");
    let msg: Value = serde_json::from_slice(&bytes).expect("json ok");
    (status, msg)
}

/// Хранилище общего HTTP-фейка blob-канала: ключ → (байты, content-type).
pub(crate) type BlobObjects = Arc<Mutex<HashMap<String, (Vec<u8>, String)>>>;

/// Один локальный HTTP-фейк на две границы (#1256-дубли, ревью тестов
/// #1537): `/put/<key>` + `/get/<key>` для агентской заливки и S3-маршрут
/// `/<key>` для адаптера Tigris (GET без `X-Amz-Signature` → 403,
/// как приватный бакет). Прод-бакет и живые пресайны не участвуют.
pub(crate) struct BlobHttpFake {
    pub port: u16,
    pub objects: BlobObjects,
}

impl BlobHttpFake {
    pub(crate) async fn start() -> Self {
        let objects: BlobObjects = Arc::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let app = axum::Router::new().route(
            "/{*tail}",
            axum::routing::any({
                let objects = objects.clone();
                move |method: Method,
                      uri: Uri,
                      headers: HeaderMap,
                      Path(tail): Path<String>,
                      body: axum::body::Bytes| {
                    let objects = objects.clone();
                    async move {
                        // Агентские маршруты — подпрефиксы, настоящие ключи
                        // начинаются с `blobs/`, коллизий нет.
                        let (verb, key) = if let Some(k) = tail.strip_prefix("put/") {
                            ("put", k)
                        } else if let Some(k) = tail.strip_prefix("get/") {
                            ("get", k)
                        } else {
                            ("s3", tail.as_str())
                        };
                        match (verb, method) {
                            ("put", Method::PUT) | ("s3", Method::PUT) => {
                                let ctype = headers
                                    .get("content-type")
                                    .and_then(|v| v.to_str().ok())
                                    .unwrap_or_default()
                                    .to_string();
                                objects
                                    .lock()
                                    .expect("lock")
                                    .insert(key.to_string(), (body.to_vec(), ctype));
                                blob_response(StatusCode::OK, None, Vec::new())
                            }
                            ("get", Method::GET) => fetch(&objects, key),
                            ("s3", Method::HEAD) => {
                                let signed =
                                    uri.query().is_some_and(|q| q.contains("X-Amz-Signature="));
                                if !signed {
                                    return blob_response(
                                        StatusCode::FORBIDDEN,
                                        Some("application/xml".to_string()),
                                        Vec::new(),
                                    );
                                }
                                // Тело отдаётся полностью: hyper для HEAD
                                // отрезает его, сохраняя Content-Length.
                                fetch(&objects, key)
                            }
                            ("s3", Method::DELETE) => {
                                let signed =
                                    uri.query().is_some_and(|q| q.contains("X-Amz-Signature="));
                                if !signed {
                                    return blob_response(
                                        StatusCode::FORBIDDEN,
                                        Some("application/xml".to_string()),
                                        Vec::new(),
                                    );
                                }
                                objects.lock().expect("lock").remove(key);
                                blob_response(StatusCode::NO_CONTENT, None, Vec::new())
                            }
                            ("s3", Method::GET) => {
                                let signed =
                                    uri.query().is_some_and(|q| q.contains("X-Amz-Signature="));
                                if !signed {
                                    return blob_response(
                                        StatusCode::FORBIDDEN,
                                        Some("application/xml".to_string()),
                                        b"<Error><Code>AccessDenied</Code></Error>".to_vec(),
                                    );
                                }
                                fetch(&objects, key)
                            }
                            _ => blob_response(StatusCode::METHOD_NOT_ALLOWED, None, Vec::new()),
                        }
                    }
                }
            }),
        );
        tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });
        Self { port, objects }
    }

    /// presign-подобный PUT-URL для агентской заливки (без реальной подписи
    /// — подпись проверяют юнит-пины адаптера и живой прогон).
    pub(crate) fn agent_put_url(&self, key: &str) -> String {
        format!("http://127.0.0.1:{}/put/{}", self.port, key)
    }

    pub(crate) fn agent_get_url(&self, key: &str) -> String {
        format!("http://127.0.0.1:{}/get/{}", self.port, key)
    }
}

/// Носитель поверх BlobHttpFake для обеих MCP-приёмок пресайна (#1537)
/// и приёма текста по ключу (#1915): одна реализация BlobStore вместо
/// двух копий в tools_tests (ревью раунд 1, Low-3).
pub(crate) struct HttpBlobStore {
    pub fake: BlobHttpFake,
}

#[async_trait]
impl uwuwu_usecase::BlobStore for HttpBlobStore {
    async fn put(
        &self,
        key: &uwuwu_domain::BlobKey,
        content_type: &str,
        bytes: &[u8],
    ) -> UsecaseResult<()> {
        self.fake.objects.lock().expect("lock").insert(
            key.as_str().to_string(),
            (bytes.to_vec(), content_type.to_string()),
        );
        Ok(())
    }

    async fn get(&self, key: &uwuwu_domain::BlobKey) -> UsecaseResult<Vec<u8>> {
        self.fake
            .objects
            .lock()
            .expect("lock")
            .get(key.as_str())
            .map(|(bytes, _)| bytes.clone())
            .ok_or_else(|| {
                uwuwu_usecase::UsecaseError::Blob(format!("get {}: no such object", key.as_str()))
            })
    }

    async fn head(&self, key: &uwuwu_domain::BlobKey) -> UsecaseResult<Option<u64>> {
        Ok(self
            .fake
            .objects
            .lock()
            .expect("lock")
            .get(key.as_str())
            .map(|(bytes, _)| bytes.len() as u64))
    }
    async fn delete(&self, key: &uwuwu_domain::BlobKey) -> UsecaseResult<()> {
        self.fake.objects.lock().expect("lock").remove(key.as_str());
        Ok(())
    }
    fn presign_get_url(&self, key: &uwuwu_domain::BlobKey) -> String {
        self.fake.agent_get_url(key.as_str())
    }

    fn presign_put_url(&self, key: &uwuwu_domain::BlobKey, _content_type: &str) -> String {
        self.fake.agent_put_url(key.as_str())
    }
}

/// Памятный репозиторий метаданных вложений (#2374): та же семантика
/// свободного-линка, что PG-адаптер, без PostgreSQL.
#[derive(Default)]
pub(crate) struct MemAttachmentRepo {
    rows: Mutex<HashMap<String, uwuwu_usecase::AttachmentMeta>>,
}

#[async_trait]
impl uwuwu_usecase::AttachmentRepo for MemAttachmentRepo {
    async fn insert(&self, meta: &uwuwu_usecase::AttachmentMeta) -> UsecaseResult<()> {
        self.rows
            .lock()
            .expect("lock")
            .insert(meta.id.as_str().to_string(), meta.clone());
        Ok(())
    }
    async fn get(
        &self,
        id: &uwuwu_domain::AttachmentId,
    ) -> UsecaseResult<Option<uwuwu_usecase::AttachmentMeta>> {
        Ok(self.rows.lock().expect("lock").get(id.as_str()).cloned())
    }
    async fn mark_ready(
        &self,
        id: &uwuwu_domain::AttachmentId,
        size: u64,
        sha256: &str,
    ) -> UsecaseResult<()> {
        let mut rows = self.rows.lock().expect("lock");
        let row = rows
            .get_mut(id.as_str())
            .ok_or_else(|| uwuwu_usecase::UsecaseError::Blob("not found".into()))?;
        row.state = uwuwu_usecase::AttachmentState::Ready;
        row.size = Some(size);
        row.sha256 = Some(sha256.to_string());
        Ok(())
    }
    async fn link(
        &self,
        ids: &[uwuwu_domain::AttachmentId],
        task: i64,
        comment: Option<i64>,
        project: &str,
    ) -> UsecaseResult<()> {
        let mut rows = self.rows.lock().expect("lock");
        for id in ids {
            let row = rows
                .get(id.as_str())
                .ok_or_else(|| uwuwu_usecase::UsecaseError::Blob("not found".into()))?;
            if row.project != project || !row.is_free() {
                return Err(uwuwu_usecase::UsecaseError::Blob("not linkable".into()));
            }
        }
        for id in ids {
            let row = rows.get_mut(id.as_str()).expect("checked above");
            row.task_number = Some(task);
            row.comment_id = comment;
        }
        Ok(())
    }
    async fn list_for_task(&self, task: i64) -> UsecaseResult<Vec<uwuwu_usecase::AttachmentMeta>> {
        Ok(self
            .rows
            .lock()
            .expect("lock")
            .values()
            .filter(|m| m.task_number == Some(task))
            .cloned()
            .collect())
    }
    async fn list_gc_candidates(
        &self,
        cutoff_ms: i64,
        limit: usize,
    ) -> UsecaseResult<Vec<uwuwu_usecase::AttachmentMeta>> {
        Ok(self
            .rows
            .lock()
            .expect("lock")
            .values()
            .filter(|m| m.is_gc_candidate(cutoff_ms))
            .take(limit)
            .cloned()
            .collect())
    }
    async fn claim_gc_candidate(
        &self,
        id: &uwuwu_domain::AttachmentId,
        cutoff_ms: i64,
    ) -> UsecaseResult<Option<uwuwu_usecase::AttachmentMeta>> {
        let mut rows = self.rows.lock().expect("lock");
        match rows.get(id.as_str()) {
            Some(m) if m.is_gc_candidate(cutoff_ms) => Ok(rows.remove(id.as_str())),
            _ => Ok(None),
        }
    }
}

/// Фикстура usecase вложений поверх переданного носителя байтов (#2374).
pub(crate) fn attachments_usecase(
    store: Arc<dyn uwuwu_usecase::BlobStore>,
) -> Arc<uwuwu_usecase::AttachmentUseCase> {
    Arc::new(uwuwu_usecase::AttachmentUseCase::ready(
        store,
        Arc::new(MemAttachmentRepo::default()),
        blob_limits(),
        "https://example.test".to_string(),
    ))
}

fn fetch(objects: &BlobObjects, key: &str) -> Response {
    match objects.lock().expect("lock").get(key).cloned() {
        Some((bytes, ctype)) => blob_response(StatusCode::OK, Some(ctype), bytes),
        None => blob_response(StatusCode::NOT_FOUND, None, Vec::new()),
    }
}

fn blob_response(status: StatusCode, ctype: Option<String>, body: Vec<u8>) -> Response {
    let mut builder = Response::builder().status(status);
    if let Some(ct) = ctype {
        builder = builder.header(header::CONTENT_TYPE, ct);
    }
    builder
        .body(axum::body::Body::from(body))
        .expect("static response")
}

/// Blob-канал «не сконфигурирован»: громкий отказ с перечнем (ADR-010).
pub(crate) fn blob_usecase_missing(names: &[&str]) -> Arc<uwuwu_usecase::BlobUseCase> {
    Arc::new(uwuwu_usecase::BlobUseCase::missing(
        names.iter().map(|name| (*name).to_string()).collect(),
        blob_limits(),
    ))
}

/// Фикстура ToolHub на MemoryHub-носителе + стабах сессий/state. Вики и
/// blob-бэкенд — параметры: pins гоняют docs_* на memory-вики, диспетчерные
/// пробы — на StubWiki; blob — memory для happy-path, missing для отказов
/// (четыре точки сборки — одна фабрика, ревью #1292).
pub(crate) fn tool_hub(
    wiki: Arc<dyn WikiRepo>,
    blobs: Arc<uwuwu_usecase::BlobUseCase>,
    crons_state: Arc<dyn uwuwu_usecase::CronStateStore>,
) -> (Arc<ToolHub>, Arc<MemoryHub>) {
    let memory = Arc::new(MemoryHub::from_env());
    let board: Arc<dyn uwuwu_usecase::TaskBoardRepo> = memory.clone();
    tool_hub_on_board(wiki, blobs, crons_state, board, memory.clone())
}

/// Та же сборка с подменённой доской (пин квитанции Unverified #1437,
/// тест-ревью C2): tasks/writer смотрят на поданный носитель, остальные
/// армы — на aux. Исход set_status фейка доходит до поверхности MCP
/// сквозь настоящий TaskWriteUseCase; возвращается aux — носитель
/// остальных армов (при дефолтной сборке он же и доска, как прежде).
pub(crate) fn tool_hub_on_board(
    wiki: Arc<dyn WikiRepo>,
    blobs: Arc<uwuwu_usecase::BlobUseCase>,
    crons_state: Arc<dyn uwuwu_usecase::CronStateStore>,
    board: Arc<dyn uwuwu_usecase::TaskBoardRepo>,
    aux: Arc<MemoryHub>,
) -> (Arc<ToolHub>, Arc<MemoryHub>) {
    tool_hub_on_boards(
        wiki,
        blobs,
        crons_state,
        board,
        aux,
        vec![("uwuwu".to_string(), "Задачи uwuwu".to_string())],
    )
}

/// Та же сборка с явным списком досок (#1812): топология инстанса (тёзки
/// на доске проекта при пустой дефолтной) собирается общей фабрикой, а не
/// копией разводки ToolHub.
pub(crate) fn tool_hub_on_boards(
    wiki: Arc<dyn WikiRepo>,
    blobs: Arc<uwuwu_usecase::BlobUseCase>,
    crons_state: Arc<dyn uwuwu_usecase::CronStateStore>,
    board: Arc<dyn uwuwu_usecase::TaskBoardRepo>,
    aux: Arc<MemoryHub>,
    boards: Vec<(String, String)>,
) -> (Arc<ToolHub>, Arc<MemoryHub>) {
    let fields: Arc<dyn uwuwu_usecase::IssueFieldStore> = aux.clone();
    let sessions_router = Arc::new(uwuwu_usecase::SessionRouter::uniform(Arc::new(
        StubSessions,
    )));
    let tick_state: Arc<dyn uwuwu_usecase::TickStateStore> = Arc::new(StubState);
    let writer = Arc::new(TaskWriteUseCase {
        board: board.clone(),
        fields,
        boards: boards.clone(),
        clock: Arc::new(SystemClock),
        state: tick_state.clone(),
    });
    let tools = Arc::new(ToolHub {
        tasks: Arc::new(TaskView::new(
            board.clone(),
            boards.clone(),
            "acme/hub".to_string(),
        )),
        goals: Arc::new(uwuwu_usecase::GoalsView::new(
            aux.clone(),
            vec!["uwuwu".to_string()],
            "https://github.com/acme/hub/milestones".into(),
        )),
        docs: Arc::new(uwuwu_usecase::DocsView::new(wiki.clone())),
        grep: Arc::new(uwuwu_usecase::DocsGrepUseCase { wiki: wiki.clone() }),
        person: Arc::new(uwuwu_usecase::PersonView::new(wiki.clone())),
        writer: writer.clone(),
        questions: Arc::new(uwuwu_usecase::QuestionsUseCase {
            board: board.clone(),
            boards: boards.clone(),
            sessions: sessions_router.clone(),
            state: tick_state,
            clock: Arc::new(SystemClock),
            writer,
        }),
        wiki: wiki.clone(),
        sessions: sessions_router,
        search: Arc::new(uwuwu_usecase::SearchUseCase { semantic: None }),
        blobs,
        attachments: attachments_usecase(Arc::new(crate::s3::MemoryBlobStore::default())),
        secrets: secrets_usecase(),
        crons: Arc::new(uwuwu_usecase::CronUseCase::new(
            wiki,
            Arc::new(uwuwu_usecase::SessionRouter::uniform(Arc::new(
                StubSessions,
            ))),
            Arc::new(SystemClock),
            Arc::new(models_fixture()),
            Default::default(),
            7,
            crons_state,
        )),
        prs: None,
        project_repos: std::collections::HashMap::new(),
    });
    (tools, aux)
}

/// Вызов инструмента через настоящий MCP-провод (POST /mcp, JSON-RPC
/// tools/call) — общий хелпер для пинов уровня провода (#1256, третья
/// копия развязана в #1576). Роутер и токен отдаёт тест: фикстура не
/// навязывает контур.
pub(crate) async fn mcp_call(
    app: &axum::Router,
    token: &str,
    name: &str,
    args: serde_json::Value,
) -> serde_json::Value {
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let payload = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": name, "arguments": args }
    });
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(payload.to_string()))
                .expect("request ok"),
        )
        .await
        .expect("service ok");
    assert_eq!(res.status(), axum::http::StatusCode::OK);
    let bytes = res.into_body().collect().await.expect("body ok").to_bytes();
    serde_json::from_slice(&bytes).expect("json ok")
}

/// body_hash из fm-шапки вывода task_get (общий для tools_tests и
/// wire-проб mcp.rs — identical-code #1256).
pub(crate) fn fm_hash(task_get: &str) -> String {
    task_get
        .lines()
        .find_map(|l| l.strip_prefix("body_hash: "))
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// Номер задачи из квитанции create (#2270): JSON-объект — поле
/// `number`; legacy-строка «task #N …» — первое слово после префикса.
pub(crate) fn receipt_number(receipt: &str) -> u64 {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(receipt) {
        if let Some(n) = v["number"].as_u64() {
            return n;
        }
    }
    receipt
        .trim_start_matches("task #")
        .split(' ')
        .next()
        .unwrap_or_default()
        .parse()
        .expect("номер в квитанции")
}

#[async_trait]
impl WikiRepo for StubWiki {
    async fn doc_shas(&self) -> UsecaseResult<Vec<(String, String)>> {
        Ok(vec![])
    }
    async fn read_doc(&self, _slug: &str) -> UsecaseResult<Option<String>> {
        Ok(None)
    }
    async fn list_docs(&self, _prefix: &str) -> UsecaseResult<Vec<String>> {
        Ok(vec![])
    }
    async fn write_doc(&self, _: &str, _: &str, _: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn append_doc(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _now: &str,
    ) -> UsecaseResult<uwuwu_usecase::AppendOutcome> {
        Ok(uwuwu_usecase::AppendOutcome {
            lines: 0,
            fm: uwuwu_usecase::fm_guard::AppendFm::NoHeader,
        })
    }
}

/// Сессии в пробах не вызываются: гварды армов стреляют до gateway.
pub(crate) struct StubSessions;

/// Учёт кронов в пробах: seeded-ряды для рендер-проб cron_list
/// (пустое состояние — дефолт: все кроны «never»).
#[derive(Default)]
pub(crate) struct StubCronState {
    rows: std::sync::Mutex<std::collections::HashMap<String, uwuwu_usecase::CronRow>>,
}

impl StubCronState {
    /// Сидирует ряд учёта крона (имя крона — средний сегмент слага).
    pub(crate) fn with_row(self, name: &str, row: uwuwu_usecase::CronRow) -> Self {
        self.rows
            .lock()
            .expect("stub state lock")
            .insert(name.to_string(), row);
        self
    }
}

impl uwuwu_usecase::CronStateStore for StubCronState {
    fn cron_row(&self, name: &str) -> uwuwu_usecase::CronRow {
        self.rows
            .lock()
            .expect("stub state lock")
            .get(name)
            .cloned()
            .unwrap_or_default()
    }
    fn set_cron_row(&self, name: &str, row: uwuwu_usecase::CronRow) {
        self.rows
            .lock()
            .expect("stub state lock")
            .insert(name.to_string(), row);
    }
    fn save(&self) -> UsecaseResult<()> {
        Ok(())
    }
}

#[async_trait]
impl AgentSessionGateway for StubSessions {
    async fn create_session(&self, _: &SessionSpec) -> UsecaseResult<String> {
        Ok("ses_stub".into())
    }
    async fn prompt(&self, _: &str, _: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn run_command(&self, _: &str, _: &str, _: &str, _: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn liveness(&self, _: &str) -> Liveness {
        Liveness::Unknown
    }
    async fn delete_session(&self, _: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn last_activity_ms(&self, _: &str) -> UsecaseResult<Option<u64>> {
        Ok(None)
    }
    async fn list_sessions(&self) -> UsecaseResult<Vec<SessionInfo>> {
        Ok(vec![])
    }
    async fn export_session(&self, _: &str) -> UsecaseResult<String> {
        Ok(String::new())
    }
    async fn last_assistant_reply(
        &self,
        _: &str,
    ) -> UsecaseResult<Option<uwuwu_usecase::AssistantReply>> {
        Ok(None)
    }
}

/// Гейтвей с заданным текстом экспорта (#1892): проба редакции
/// `session_export` — текст с значением обязан выйти замазанным.
pub(crate) struct ExportStubSessions {
    pub text: String,
}

#[async_trait]
impl AgentSessionGateway for ExportStubSessions {
    async fn create_session(&self, _: &SessionSpec) -> UsecaseResult<String> {
        Ok("ses_stub".into())
    }
    async fn prompt(&self, _: &str, _: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn run_command(&self, _: &str, _: &str, _: &str, _: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn liveness(&self, _: &str) -> Liveness {
        Liveness::Unknown
    }
    async fn delete_session(&self, _: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn last_activity_ms(&self, _: &str) -> UsecaseResult<Option<u64>> {
        Ok(None)
    }
    async fn list_sessions(&self) -> UsecaseResult<Vec<SessionInfo>> {
        Ok(vec![])
    }
    async fn export_session(&self, _: &str) -> UsecaseResult<String> {
        Ok(self.text.clone())
    }
    async fn last_assistant_reply(
        &self,
        _: &str,
    ) -> UsecaseResult<Option<uwuwu_usecase::AssistantReply>> {
        Ok(None)
    }
}

/// Гейтвей «сессии нет нигде» (#2496): экспорт любого id — typed
/// SessionNotFound, список жив и пуст (prefix-скан полон, кандидатов
/// нет). Пин вердикта session_gone в tools_pins_tests.
pub(crate) struct NotFoundStubSessions;

#[async_trait]
impl AgentSessionGateway for NotFoundStubSessions {
    async fn create_session(&self, _: &SessionSpec) -> UsecaseResult<String> {
        Ok("ses_stub".into())
    }
    async fn prompt(&self, _: &str, _: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn run_command(&self, _: &str, _: &str, _: &str, _: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn liveness(&self, _: &str) -> Liveness {
        Liveness::Unknown
    }
    async fn delete_session(&self, _: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn last_activity_ms(&self, _: &str) -> UsecaseResult<Option<u64>> {
        Ok(None)
    }
    async fn list_sessions(&self) -> UsecaseResult<Vec<SessionInfo>> {
        Ok(vec![])
    }
    async fn export_session(&self, s: &str) -> UsecaseResult<String> {
        Err(uwuwu_usecase::UsecaseError::SessionNotFound(format!(
            "export {s}: HTTP 404"
        )))
    }
    async fn last_assistant_reply(
        &self,
        _: &str,
    ) -> UsecaseResult<Option<uwuwu_usecase::AssistantReply>> {
        Ok(None)
    }
}

/// Гейтвей транспортно мёртвого исполнителя (#2496): экспорт любого id —
/// Session-ошибка (не not-found класс), список жив и пуст (prefix-скан
/// полон). Пара с NotFoundStubSessions — смешанный веер: вердикта
/// session_gone быть не должно (сессия может жить на недоступном).
pub(crate) struct TransportStubSessions;

#[async_trait]
impl AgentSessionGateway for TransportStubSessions {
    async fn create_session(&self, _: &SessionSpec) -> UsecaseResult<String> {
        Ok("ses_stub".into())
    }
    async fn prompt(&self, _: &str, _: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn run_command(&self, _: &str, _: &str, _: &str, _: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn liveness(&self, _: &str) -> Liveness {
        Liveness::Unknown
    }
    async fn delete_session(&self, _: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn last_activity_ms(&self, _: &str) -> UsecaseResult<Option<u64>> {
        Ok(None)
    }
    async fn list_sessions(&self) -> UsecaseResult<Vec<SessionInfo>> {
        Ok(vec![])
    }
    async fn export_session(&self, s: &str) -> UsecaseResult<String> {
        Err(uwuwu_usecase::UsecaseError::Session(format!(
            "export {s}: HTTP 502 Bad Gateway (transport)"
        )))
    }
    async fn last_assistant_reply(
        &self,
        _: &str,
    ) -> UsecaseResult<Option<uwuwu_usecase::AssistantReply>> {
        Ok(None)
    }
}

/// No-op TickStateStore: писателю нужен факт вызова mark_own_comment,
/// состояние в пробах не проверяется.
pub(crate) struct StubState;

impl TickStateStore for StubState {
    fn last_comment_id_for(&self, _: &str, _: u64, _: Slot, _: &str) -> Option<String> {
        None
    }
    fn set_last_comment_id_for(&self, _: &str, _: u64, _: Slot, _: &str, _: &str) {}
    fn last_seen_status(&self, _: &str, _: u64) -> Option<Status> {
        None
    }
    fn set_last_seen_status(&self, _: &str, _: u64, _: Status) {}
    fn dreamer_mark(&self, _: &str) -> Option<DreamerMark> {
        None
    }
    fn mark_dreamer(&self, _: &str, _: DreamerMark) {}
    fn dreamer_session(&self, _: &str) -> Option<String> {
        None
    }
    fn link_dreamer_session(&self, _: &str, _: &str) {}
    fn prune_dreamer(&self, _: &std::collections::HashSet<String>, _now_ms: u64) {}
    fn last_spawn_ms(&self, _: &str, _: u64, _: Slot) -> Option<u64> {
        None
    }
    fn mark_spawn(&self, _: &str, _: u64, _: Slot, _: u64) {}
    fn clear_spawn_ms(&self, _: &str, _: u64, _: Slot) {}
    fn round_reentry_pending(&self, _: &str, _: u64) -> bool {
        false
    }
    fn set_round_reentry_pending(&self, _: &str, _: u64) {}
    fn clear_round_reentry_pending(&self, _: &str, _: u64) {}
    fn dev_boundary(&self, _: &str, _: u64) -> Option<(u32, bool)> {
        None
    }
    fn set_dev_boundary(&self, _: &str, _: u64, _: Option<(u32, bool)>) {}
    fn dev_resume(&self, _: &str, _: u64) -> Option<u32> {
        None
    }
    fn set_dev_resume(&self, _: &str, _: u64, _: Option<u32>) {}
    fn last_analys_ms(&self, _: &str, _: u64) -> Option<u64> {
        None
    }
    fn mark_analys_spawn(&self, _: &str, _: u64, _: u64) {}
    fn last_analys_review_ms(&self, _: &str, _: u64) -> Option<u64> {
        None
    }
    fn mark_analys_review_spawn(&self, _: &str, _: u64, _: u64) {}
    fn analys_loop(&self, _: &str, _: u64) -> Option<(Status, u32)> {
        None
    }
    fn set_analys_loop(&self, _: &str, _: u64, _: Status, _: u32) {}
    fn clear_analys_loop(&self, _: &str, _: u64) {}
    fn analys_review_loop(&self, _: &str, _: u64) -> Option<(Status, u32)> {
        None
    }
    fn set_analys_review_loop(&self, _: &str, _: u64, _: Status, _: u32) {}
    fn clear_analys_review_loop(&self, _: &str, _: u64) {}
    fn prune_analys_guards(&self, _: &std::collections::HashSet<String>) {}
    fn stall_ping(&self, _: &str, _: u64) -> Option<(Status, u64, u32)> {
        None
    }
    fn mark_stall_ping(&self, _: &str, _: u64, _: Status, _: u64) {}
    fn clear_stall(&self, _: &str, _: u64) {}
    fn lost_session(&self, _: &str, _: u64) -> Option<(Status, u32)> {
        None
    }
    fn mark_lost_session(&self, _: &str, _: u64, _: Status) {}
    fn clear_lost_session(&self, _: &str, _: u64) {}
    fn class_conflict_explained(&self, _: &str, _: u64) -> bool {
        false
    }
    fn set_class_conflict_explained(&self, _: &str, _: u64, _: bool) {}
    fn spawn_loop(&self, _: &str, _: u64, _: Slot) -> Option<(Status, u32)> {
        None
    }
    fn set_spawn_loop(&self, _: &str, _: u64, _: Slot, _: Status, _: u32) {}
    fn clear_spawn_loop(&self, _: &str, _: u64, _: Slot) {}
    fn reset_stale_spawn_loops(&self, _: &str, _: u64, _: Status) {}
    fn review_rounds(&self, _: &str, _: u64) -> u32 {
        0
    }
    fn set_review_rounds(&self, _: &str, _: u64, _: u32) {}
    fn review_verdict(&self, _: &str, _: u64) -> Option<uwuwu_domain::ReviewVerdict> {
        None
    }
    fn set_review_verdict(&self, _: &str, _: u64, _: Option<uwuwu_domain::ReviewVerdict>) {}
    fn own_comment(&self, _: &str) -> bool {
        false
    }
    fn mark_own_comment(&self, _: &str, _: u64) {}
    fn master_binding(&self, _: &str, _: &str) -> Option<(String, String, String)> {
        None
    }
    fn set_master_binding(&self, _: &str, _: &str, _: &str, _: &str, _: &str) {}
    fn master_compact_ms(&self, _: &str, _: &str) -> u64 {
        0
    }
    fn set_master_compact_ms(&self, _: &str, _: &str, _: u64) {}
    fn prune_master_role(&self, _: &str, _: &std::collections::HashSet<String>) -> bool {
        false
    }
    fn save(&self) -> UsecaseResult<()> {
        Ok(())
    }
}

/// Стенд REST-пинов секретов (#2507): юзкейс секретов — параметром.
pub(crate) fn secrets_stand(secrets: Arc<SecretsUseCase>) -> axum::Router {
    let pool = crate::db::open_pool("postgres://127.0.0.1:1/secrets_ui_tests").expect("lazy pool");
    let pg = Arc::new(crate::board::PostgresBoard::new(
        pool,
        vec![("uwuwu".into(), "Задачи uwuwu".into())],
    ));
    let clock: Arc<dyn Clock> = Arc::new(crate::clock::SystemClock);
    let sessions = Arc::new(SessionRouter::uniform(Arc::new(StubSessions)));
    let writer = Arc::new(TaskWriteUseCase {
        board: pg.clone(),
        fields: pg.clone(),
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
        clock: clock.clone(),
        state: Arc::new(StubState),
    });
    let crons = Arc::new(CronUseCase::new(
        Arc::new(StubWiki),
        sessions.clone(),
        clock,
        Arc::new(models_fixture()),
        Default::default(),
        7,
        Arc::new(StubCronState::default()),
    ));
    let att = Arc::new(uwuwu_usecase::AttachmentUseCase::ready(
        Arc::new(crate::s3::MemoryBlobStore::default()),
        pg.clone(),
        crate::api::test_support::blob_limits(),
        "https://example.test".into(),
    ));
    let ui_state = Arc::new(UiState {
        pg,
        writer,
        sessions,
        wiki: Arc::new(StubWiki),
        crons,
        attachments: att.clone(),
        blobs: blob_usecase(),
        secrets,
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
    });
    let state = Arc::new(crate::api::http::AppState {
        mode: "test",
        wiki_db: None,
        gate_cookie: Some(Arc::new("oc_gate=test-hash".into())),
        login_password: None,
        web_login_limiter: Arc::new(crate::api::oauth::IpLimiter::new(
            10,
            900_000,
            Arc::new(crate::clock::SystemClock),
        )),
        ui: Some(ui_state),
        attachments: Some(att),
        oauth: None,
    });
    crate::api::http::router(state)
}

pub(crate) async fn secrets_call(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
    cookie: bool,
) -> (StatusCode, HeaderMap, Value) {
    let mut req = Request::builder().method(method).uri(uri);
    if cookie {
        req = req.header("cookie", "oc_gate=test-hash");
    }
    if body.is_some() {
        req = req.header("content-type", "application/json");
    }
    let res = app
        .clone()
        .oneshot(
            req.body(Body::from(body.map(|b| b.to_string()).unwrap_or_default()))
                .unwrap(),
        )
        .await
        .expect("service");
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .expect("body");
    (
        status,
        headers,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

pub(crate) async fn secrets_call_ok(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> Value {
    let (st, _, v) = secrets_call(app, method, uri, body, true).await;
    assert_eq!(st, StatusCode::OK, "{method} {uri}: {v}");
    v
}
