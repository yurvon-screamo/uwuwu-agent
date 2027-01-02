//! REST-клиент интерфейса (#1531 С7, wasm в сервере — #2362): транспорт
//! один — wasm fetch через web-sys (`web_transport`), ответы каналом
//! в egui-цикл. Десктопный нативный клиент вырезан (#2363): под native
//! target остались заглушки spawn_* для тестов либы.

use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct Api {
    // Читает только wasm-транспорт; натив (тесты) адрес не использует.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub(crate) base: String,
    // Записывающий мок (#2371): Some только у debug_mock под native.
    #[allow(dead_code)]
    pub(crate) mock: Option<Arc<Mutex<Vec<MockRequest>>>>,
}

/// Один записанный запрос мока (#2371): метод, путь и тело дословно,
/// как их отдал бы prod-код wasm-транспорту.
#[derive(Debug, Clone, PartialEq)]
pub struct MockRequest {
    pub method: String,
    pub path: String,
    pub body: Value,
}

/// Ручка мока для тестов (#2371): чтение записи и её очистка.
#[derive(Clone)]
pub struct MockHandle {
    inner: Arc<Mutex<Vec<MockRequest>>>,
}

impl MockHandle {
    pub fn requests(&self) -> Vec<MockRequest> {
        self.inner
            .lock()
            .expect("мьютекс записи мока отравлен: инвариант MockHandle нарушен двойной паникой")
            .clone()
    }

    pub fn clear(&self) {
        self.inner
            .lock()
            .expect("мьютекс записи мока отравлен: инвариант MockHandle нарушен двойной паникой")
            .clear();
    }
}

pub enum Msg {
    Projects(Vec<ProjectRow>),
    Board(Vec<TaskRow>),
    Card(Box<TaskCard>),
    Goals(Vec<GoalRow>),
    Crons(Vec<CronRow>),
    Devices(Vec<DeviceRow>),
    /// Ошибка чтения списка устройств (#2415): отдельный канал,
    /// чтобы сбой GET не поглощался веткой мутаций в `Done(Err)`.
    DevicesFailed(String),
    /// Карты моделей спавна из реестра (#2475): ответ редактора карт.
    SpawnSettings(SpawnSettings),
    /// Ошибка чтения карт моделей: текст — в модалку редактора.
    SpawnSettingsFailed(String),
    Connections(Vec<ConnectionRow>),
    /// Ошибка чтения списка подключений (#2375): отдельный канал,
    /// чтобы вкладка показала Failed-текст, а 401 ушёл на Login.
    ConnectionsFailed(String),
    /// Ответ регистрации пользователя из UI (#2375): секрет живёт
    /// только здесь и в поле App до закрытия модалки.
    Registered {
        client_id: String,
        client_secret: String,
    },
    Done(Result<Value, String>),
    /// Файл из буфера обмена или файл-пикера (#2374): paste-слушатель
    /// wasm-транспорта читает байты и шлёт сюда; App маршрутизирует в
    /// сфокусированное attach-поле.
    AttachFile {
        name: String,
        bytes: Vec<u8>,
    },
    /// Исход загрузки вложения (#2374): field — ключ поля-получателя.
    AttachDone {
        token: u64,
        field: &'static str,
        name: String,
        result: Result<AttachReceipt, String>,
    },
    /// Ответ экрана входа (#2416): Err — человеческий текст ошибки
    /// для формы, не статус-строка workspace.
    Login(Result<(), String>),
    /// Список слагов вики (#2414 ревью Common-1): контекст и префикс
    /// запроса едут тегом — ответ применяется только к совпадающему
    /// состоянию, навигация во время запроса картинку не путает.
    WikiList(crate::wiki::WikiCtx, String, Result<Vec<String>, String>),
    /// Документ вики (#2414): тег контекста, префикса и слага.
    WikiDoc(
        crate::wiki::WikiCtx,
        String,
        String,
        Result<crate::wiki::WikiDoc, String>,
    ),
    /// Исход сохранения вики (#2414): тег контекста и префикса;
    /// предупреждение — половинчатое перемещение.
    WikiSaved(
        crate::wiki::WikiCtx,
        String,
        Result<WikiSaveOutcome, String>,
    ),
    /// Исход удаления вики (#2414): тег контекста и префикса.
    WikiDeleted(crate::wiki::WikiCtx, String, Result<String, String>),
    /// Публичный список гайда (#2446): отдельный канал — ошибка
    /// гостевого экрана не уходит в центральный 401-контур.
    PublicList(Result<PublicListData, String>),
    /// Публичный документ (#2446): тег слага запроса.
    PublicDoc(String, Result<crate::public::PublicDoc, String>),
    /// Выход выполнен (#2416): экран логина, поля очищены.
    LoggedOut,
    /// Список секретов проекта (#2507): только ключи и описания.
    Secrets(Vec<SecretRow>),
    /// Ошибка чтения списка секретов: отдельный канал, как DevicesFailed.
    SecretsFailed(String),
    /// Reveal значения по явному действию (#2507): ключ + результат.
    SecretRevealed {
        project: String,
        key: String,
        value: Result<String, String>,
    },
}

/// Итог сохранения документа вики (#2414).
#[derive(Debug, Clone)]
pub struct WikiSaveOutcome {
    pub slug: String,
    pub warning: Option<String>,
}

/// Пути вики-эндпоинтов (#2414): слаг — сырые сегменты пути, как у
/// соседних спавнов; префикс списка — percent-encoded query.
pub fn wiki_list_path(prefix: &str) -> String {
    format!("/api/wiki/docs?prefix={}", percent_encode(prefix))
}

/// Пути эндпоинтов секретов (#2507): проект и ключ — сегменты,
/// percent-encoded по отдельности (ключи с `?`/`%`/кириллицей).
pub fn secrets_list_path(project: &str) -> String {
    format!("/api/projects/{}/secrets", percent_encode(project))
}

pub fn secrets_key_path(project: &str, key: &str) -> String {
    format!(
        "/api/projects/{}/secrets/{}",
        percent_encode(project),
        percent_encode(key)
    )
}

pub fn secrets_reveal_path(project: &str, key: &str) -> String {
    format!("{}/reveal", secrets_key_path(project, key))
}

/// Строка списка секретов (#2507): значения в типе нет по построению.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SecretRow {
    pub key: String,
    #[serde(default)]
    pub description: Option<String>,
}

pub fn wiki_doc_path(slug: &str) -> String {
    // Каждый сегмент percent-encoded (ревью Low-1): «?» и «#» в имени
    // не обрежут путь в wasm-транспорте; разделители-слэши сохранены.
    let encoded: Vec<String> = slug.split('/').map(percent_encode).collect();
    format!("/api/wiki/docs/{}", encoded.join("/"))
}

/// Список публичного гайда из DTO сервера (#2446).
#[derive(Debug, Clone, PartialEq)]
pub struct PublicListData {
    pub guide_title: String,
    pub docs: Vec<crate::public::PublicEntry>,
}

/// Путь публичного списка (#2446): без гейта, без состояния.
pub fn public_list_path() -> String {
    "/api/public/docs".to_string()
}

/// Путь публичного документа (#2446): сегменты percent-encoded,
/// как у вики-вызовов.
pub fn public_doc_path(slug: &str) -> String {
    let encoded: Vec<String> = slug.split('/').map(percent_encode).collect();
    format!("/api/public/docs/{}", encoded.join("/"))
}

/// Квитанция загрузки вложения для сниппета в тексте поля (#2374).
#[derive(Debug, Clone)]
pub struct AttachReceipt {
    pub id: String,
    pub url: String,
    pub filename: String,
}

/// Один upload вложения в spawn_upload обоих транспортов (#2374).
#[derive(Debug, Clone)]
pub struct UploadJob {
    pub token: u64,
    pub field: &'static str,
    pub name: String,
    pub bytes: Vec<u8>,
    pub task: Option<i64>,
    pub project: String,
}

/// Путь upload-роута с query (#2374): имя файла percent-encoded.
pub fn upload_path(filename: &str, task: Option<i64>, project: &str) -> String {
    let mut path = format!("/api/attachments?filename={}", percent_encode(filename));
    if let Some(n) = task {
        path.push_str(&format!("&task={n}"));
    } else {
        path.push_str(&format!("&project={}", percent_encode(project)));
    }
    path
}

pub fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Строка общего списка проектов (#2416): имя и описание с сервера
/// (у конфиг-проектов описание пустое до реестра #2424); `device` —
/// имя ноды из реестра устройств (#2475), плашка на карточке проекта.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ProjectRow {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub device: Option<String>,
    /// Метрики карточки (S4 #2508, серверный агрегат К4).
    #[serde(default)]
    pub needs_attention_count: i64,
    #[serde(default)]
    pub in_work_count: i64,
    #[serde(default)]
    pub total_count: i64,
    #[serde(default)]
    pub last_activity_ms: Option<i64>,
}

impl ProjectRow {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            description: String::new(),
            device: None,
            needs_attention_count: 0,
            in_work_count: 0,
            total_count: 0,
            last_activity_ms: None,
        }
    }
}

/// Человекочитаемая давность активности карточки проекта (S4 #2508):
/// «только что» / «N мин назад» / «N ч назад» / «N дн назад» с
/// округлением до целой единицы; None при отсутствии метки времени.
pub fn relative_ru(last_ms: i64, now_ms: i64) -> Option<String> {
    if last_ms <= 0 {
        return None;
    }
    let diff_s = ((now_ms - last_ms) / 1000).max(0);
    if diff_s < 45 {
        return Some("только что".into());
    }
    if diff_s < 3599 {
        let m = ((diff_s + 30) / 60).max(1);
        return Some(format!("{m} мин назад"));
    }
    if diff_s < 86399 {
        let h = ((diff_s + 1800) / 3600).max(1);
        return Some(format!("{h} ч назад"));
    }
    let d = ((diff_s + 43200) / 86400).max(1);
    Some(format!("{d} дн назад"))
}

/// Текущее время в мс эпохи (подпись давности карточки проекта).
/// #2520: на wasm32-unknown-unknown SystemTime::now() паникует —
/// время только через JS Date (паттерн dt_parts в widgets.rs).
pub fn now_ms() -> i64 {
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Date::now() as i64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct TaskRow {
    pub number: i64,
    pub title: String,
    pub status: String,
    pub stage_slot: Option<String>,
    pub kind: Option<String>,
    pub priority: String,
    pub complexity: String,
    pub depth: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CommentRow {
    pub id: i64,
    pub actor_kind: String,
    pub actor_ref: Option<String>,
    /// Канал комментария (#2399); старые снимки без поля — вывод из актора.
    #[serde(default)]
    pub channel: String,
    pub body: String,
    pub reply_to: Option<i64>,
    pub created_ms: i64,
}

impl CommentRow {
    /// Канал строки: серверное значение или вывод по `actor_kind`
    /// (легаси-снимки до миграции #2399).
    pub fn channel_name(&self) -> String {
        if self.channel.is_empty() {
            channel_of_actor(&self.actor_kind).to_string()
        } else {
            self.channel.clone()
        }
    }
}

/// Канал по роли автора — зеркало табличного бэкфилла (#2399 UC-2)
/// для строк без серверного канала.
pub fn channel_of_actor(actor_kind: &str) -> &'static str {
    match actor_kind {
        "owner" => "user",
        "analyst" => "analys",
        "design" | "plan-reviewer" => "design",
        "developer" | "code-quality-reviewer" => "dev",
        "tester" | "test-reviewer" => "test",
        _ => "system",
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct SessionRow {
    pub slot: String,
    pub session_id: String,
}

/// Строка полосы вложений карточки (#2374): только ready.
#[derive(Debug, Clone, Deserialize)]
pub struct AttachmentRow {
    pub id: String,
    pub filename: String,
    pub content_type: String,
    pub size: Option<i64>,
    pub comment_id: Option<i64>,
    pub created_ms: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TaskCard {
    pub number: i64,
    pub project: String,
    pub title: String,
    pub status: String,
    pub kind: Option<String>,
    pub priority: String,
    pub complexity: String,
    pub depth: String,
    pub automerge: bool,
    pub direct: bool,
    #[serde(default)]
    pub close_needs_reason: bool,
    pub branch: Option<String>,
    pub pr: Option<String>,
    pub prev_status: Option<String>,
    pub statement: String,
    pub result: String,
    pub comments: Vec<CommentRow>,
    pub sessions: Vec<SessionRow>,
    #[serde(default)]
    pub attachments: Vec<AttachmentRow>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GoalRow {
    pub id: i64,
    pub title: String,
    pub body: String,
    pub status: String,
}

/// Строка реестра устройств контура (#2415, #2475): статус `online`
/// вычисляет сервер из `last_seen_ms`, клиент флаг не хранит; поля
/// исполнителя (url/роль/привязки) — серверные, как пришли.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct DeviceRow {
    pub id: i64,
    pub name: String,
    pub spec: String,
    pub online: bool,
    pub last_seen_ms: i64,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub projects: Vec<String>,
}

fn default_enabled() -> bool {
    true
}

/// Значение алиаса spawn_settings (#2738): строка — только основная
/// модель; объект {main, fallback} — с фолбэк-моделью на случай
/// недоступности основной (пик-окно провайдера, HTTP 429).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AliasModel {
    Plain(String),
    Full {
        main: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<String>,
    },
}

impl AliasModel {
    pub fn main(&self) -> &str {
        match self {
            AliasModel::Plain(main) => main,
            AliasModel::Full { main, .. } => main,
        }
    }

    pub fn fallback(&self) -> Option<&str> {
        match self {
            AliasModel::Plain(_) => None,
            AliasModel::Full { fallback, .. } => fallback.as_deref(),
        }
    }
}

/// Карты моделей спавна spawn_settings (#2475): алиасы → raw-модель
/// с опциональным фолбэком (#2738), назначения агент → алиас.
/// Редактор в экране устройств.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SpawnSettings {
    #[serde(default)]
    pub aliases: std::collections::HashMap<String, AliasModel>,
    #[serde(default)]
    pub assignments: std::collections::HashMap<String, String>,
}

/// Фиксированное «сейчас» сидов экрана устройств (#2415): снапшоты
/// детерминированы, относительное время сидов считается от него.
/// Только тестовый контур (фича `test-support`).
#[cfg(feature = "test-support")]
pub const DEBUG_DEVICES_NOW_MS: i64 = 1_800_000_000_000;

#[derive(Debug, Clone, Deserialize)]
pub struct CronRow {
    pub name: String,
    pub title: String,
    pub schedule: String,
    /// Русская подпись расписания сервера (S8 #2508, К5).
    #[serde(default)]
    pub schedule_ru: String,
    #[serde(default)]
    pub active: bool,
    pub project: String,
    pub agent: Option<String>,
    pub last_fire_ms: Option<i64>,
    pub next_fire_ms: Option<i64>,
    /// Учёт отказов (#2828): зеркало DTO сервера, секретов нет.
    #[serde(default)]
    pub fails: u32,
    #[serde(default)]
    pub last_fail_ms: Option<i64>,
    #[serde(default)]
    pub last_fail_reason: Option<String>,
    #[serde(default)]
    pub last_miss_ms: Option<i64>,
    #[serde(default)]
    pub last_miss_reason: Option<String>,
    pub body: String,
}

/// Строка списка OAuth-подключений (#2375): зеркало DTO сервера,
/// секретов в списке нет по построению.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ConnectionRow {
    pub client_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub redirect_uris: Vec<String>,
    #[serde(default)]
    pub allowed_scopes: Vec<String>,
    #[serde(default)]
    pub default_scopes: Vec<String>,
    #[serde(default)]
    pub grant_types: Vec<String>,
    #[serde(default)]
    pub authorized: bool,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub updated_ms: u64,
}

impl Api {
    pub fn new(base: String) -> Self {
        Self { base, mock: None }
    }
}

/// Native-заглушки (#2363): десктопного транспорта нет, UI живёт только
/// в браузере. Под native target либа нужна тестам (снапшот доски) —
/// spawn_* честно отвечают ошибкой в канал, как недоступный сервер.
#[cfg(not(target_arch = "wasm32"))]
impl Api {
    fn stub(tx: Sender<Msg>) {
        let _ = tx.send(Msg::Done(Err(
            "native transport removed (#2363): интерфейс работает только в браузере".into(),
        )));
    }

    /// Тестовый мок (#2371): запросы записываются в `MockHandle` и
    /// молчат — ответы тест инжектит в канал `Msg` сам. Честная
    /// Err-заглушка `Api::new` для этого не годится: она съедает ожидание
    /// сохранения раньше инъекции успеха. Пути читающих вызовов
    /// повторяют синтезированные пути wasm-транспорта дословно.
    pub fn debug_mock() -> (Api, MockHandle) {
        let inner = Arc::new(Mutex::new(Vec::new()));
        let api = Self {
            base: String::new(),
            mock: Some(inner.clone()),
        };
        (api, MockHandle { inner })
    }

    fn record(&self, method: &str, path: String, body: Value) -> bool {
        match &self.mock {
            Some(log) => {
                log.lock().expect("мьютекс записи мока отравлен: инвариант MockHandle нарушен двойной паникой").push(MockRequest {
                    method: method.into(),
                    path,
                    body,
                });
                true
            }
            None => false,
        }
    }

    pub fn spawn_projects(&self, tx: Sender<Msg>) {
        if !self.record("GET", "/api/projects".into(), Value::Null) {
            Self::stub(tx);
        }
    }

    pub fn spawn_board(&self, tx: Sender<Msg>, project: String) {
        if !self.record("GET", format!("/api/projects/{project}/board"), Value::Null) {
            Self::stub(tx);
        }
    }

    pub fn spawn_card(&self, tx: Sender<Msg>, number: i64) {
        if !self.record("GET", format!("/api/tasks/{number}"), Value::Null) {
            Self::stub(tx);
        }
    }

    pub fn spawn_goals(&self, tx: Sender<Msg>, project: String) {
        if !self.record("GET", format!("/api/projects/{project}/goals"), Value::Null) {
            Self::stub(tx);
        }
    }

    pub fn spawn_crons(&self, tx: Sender<Msg>, project: String) {
        // Проектная выборка (#3237): вкладка «Расписание» показывает
        // только кроны текущего проекта, фильтр — на сервере.
        if !self.record("GET", format!("/api/crons?project={project}"), Value::Null) {
            Self::stub(tx);
        }
    }

    pub fn spawn_devices(&self, tx: Sender<Msg>) {
        if !self.record("GET", "/api/devices".into(), Value::Null) {
            Self::stub(tx);
        }
    }

    pub fn spawn_spawn_settings(&self, tx: Sender<Msg>) {
        if !self.record("GET", "/api/spawn-settings".into(), Value::Null) {
            Self::stub(tx);
        }
    }

    pub fn spawn_connections(&self, tx: Sender<Msg>) {
        if !self.record("GET", "/api/oauth-clients".into(), Value::Null) {
            Self::stub(tx);
        }
    }

    /// Регистрация подключения из UI (#2375): мок записывает
    /// запрос, успех тест инжектит каналом Msg::Registered.
    pub fn spawn_register_connection(&self, tx: Sender<Msg>, body: Value) {
        if !self.record("POST", "/api/oauth-clients".into(), body) {
            Self::stub(tx);
        }
    }

    pub fn spawn_send(&self, tx: Sender<Msg>, method: String, path: String, body: Value) {
        if !self.record(&method, path, body) {
            Self::stub(tx);
        }
    }

    /// Native-заглушка upload (#2374): под моком запрос записывается
    /// (method/path дословно), ответ тест инжектит AttachDone сам.
    pub fn spawn_upload(&self, tx: Sender<Msg>, job: UploadJob) {
        let UploadJob {
            token,
            field,
            name,
            bytes,
            task,
            project,
        } = job;
        let path = upload_path(&name, task, &project);
        let recorded = self.record(
            "POST",
            path,
            serde_json::json!({ "filename": name, "bytes_len": bytes.len(), "field": field }),
        );
        if !recorded {
            let _ = tx.send(Msg::AttachDone {
                token,
                field,
                name,
                result: Err(
                    "native transport removed (#2363): интерфейс работает только в браузере".into(),
                ),
            });
        }
    }

    /// Вход из экрана логина (#2416): мок записывает запрос как
    /// wasm-транспорт, ответ инжектит тест каналом Msg::Login.
    pub fn spawn_login(&self, tx: Sender<Msg>, password: String) {
        if !self.record(
            "POST",
            "/login".into(),
            serde_json::json!({ "password": password }),
        ) {
            let _ = tx.send(Msg::Login(Err(
                "native transport removed (#2363): интерфейс работает только в браузере".into(),
            )));
        }
    }

    pub fn spawn_logout(&self, tx: Sender<Msg>) {
        if !self.record("POST", "/logout".into(), serde_json::json!({})) {
            let _ = tx.send(Msg::LoggedOut);
        }
    }

    /// Вики-спавны (#2414): мок записывает метод/путь/тело дословно,
    /// ответы тест инжектит каналами Wiki*.
    pub fn spawn_wiki_list(&self, tx: Sender<Msg>, _ctx: crate::wiki::WikiCtx, prefix: String) {
        if !self.record("GET", wiki_list_path(&prefix), Value::Null) {
            Self::stub(tx);
        }
    }

    pub fn spawn_wiki_doc(
        &self,
        tx: Sender<Msg>,
        _ctx: crate::wiki::WikiCtx,
        _prefix: String,
        slug: String,
    ) {
        if !self.record("GET", wiki_doc_path(&slug), Value::Null) {
            Self::stub(tx);
        }
    }

    pub fn spawn_wiki_save(
        &self,
        tx: Sender<Msg>,
        _ctx: crate::wiki::WikiCtx,
        _prefix: String,
        slug: String,
        body: Value,
    ) {
        if !self.record("PUT", wiki_doc_path(&slug), body) {
            Self::stub(tx);
        }
    }

    pub fn spawn_wiki_delete(
        &self,
        tx: Sender<Msg>,
        _ctx: crate::wiki::WikiCtx,
        _prefix: String,
        slug: String,
        expected_sha: String,
    ) {
        let body = serde_json::json!({ "expected_sha": expected_sha });
        if !self.record("DELETE", wiki_doc_path(&slug), body) {
            Self::stub(tx);
        }
    }

    /// Публичные спавны (#2446): мок записывает метод/путь дословно,
    /// ответы тест инжектит каналами Public*.
    pub fn spawn_public_list(&self, tx: Sender<Msg>) {
        if !self.record("GET", public_list_path(), Value::Null) {
            Self::stub(tx);
        }
    }

    pub fn spawn_public_doc(&self, tx: Sender<Msg>, slug: String) {
        if !self.record("GET", public_doc_path(&slug), Value::Null) {
            Self::stub(tx);
        }
    }

    /// Список секретов (#2507): мок записывает GET, ответ — каналом.
    pub fn spawn_secrets(&self, tx: Sender<Msg>, project: String) {
        if !self.record("GET", secrets_list_path(&project), Value::Null) {
            let _ = tx.send(Msg::SecretsFailed(
                "native transport removed (#2363): интерфейс работает только в браузере".into(),
            ));
        }
    }

    /// Reveal секрета (#2507): мок записывает GET reveal.
    pub fn spawn_secret_reveal(&self, tx: Sender<Msg>, project: String, key: String) {
        if !self.record("GET", secrets_reveal_path(&project, &key), Value::Null) {
            let _ = tx.send(Msg::SecretRevealed {
                project,
                key,
                value: Err(
                    "native transport removed (#2363): интерфейс работает только в браузере".into(),
                ),
            });
        }
    }
}

/// Разборы ответов REST: единственный потребитель — wasm-транспорт.
pub fn parse_projects(v: &Value) -> Vec<ProjectRow> {
    v["projects"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    let name = p["name"].as_str()?;
                    Some(ProjectRow {
                        name: name.to_string(),
                        description: p["description"].as_str().unwrap_or("").to_string(),
                        device: p["device"].as_str().map(str::to_string),
                        needs_attention_count: p["needs_attention_count"].as_i64().unwrap_or(0),
                        in_work_count: p["in_work_count"].as_i64().unwrap_or(0),
                        total_count: p["total_count"].as_i64().unwrap_or(0),
                        last_activity_ms: p["last_activity_ms"].as_i64(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Разбор транспортной строки `HTTP <status>: <тело>` (#2416):
/// статус (0 — не HTTP-ошибка) и поле `error` JSON-тела, если есть.
fn http_error_parts(err: &str) -> (u32, Option<String>) {
    let status: u32 = err
        .strip_prefix("HTTP ")
        .and_then(|s| s.split_whitespace().next())
        .and_then(|s| s.trim_end_matches(':').parse().ok())
        .unwrap_or(0);
    let body = err.split_once(": ").map(|x| x.1).unwrap_or("");
    let json_error = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"].as_str().map(|s| s.to_string()));
    (status, json_error)
}

/// JSON-поле числового тела транспортной строки (`HTTP N: {…}`):
/// попытки/ретрай контракта S5 (#2531) живут в теле, потому что
/// транспортный слой заголовки ответа не пробрасывает.
fn http_error_num(err: &str, field: &str) -> Option<u32> {
    let body = err.split_once(": ").map(|x| x.1).unwrap_or("");
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v[field].as_u64().map(|n| n as u32))
}

/// Человеческий текст ошибки входа (#2416, форма #2531 S5): экран
/// входа показывает поле `error` JSON-тела сервера; 401 дополняется
/// остатком попыток («Осталось N попыток» с плюрализацией), 429 —
/// паузой из retry_after тела.
pub fn login_error_text(err: &str) -> String {
    let (status, json_error) = http_error_parts(err);
    match status {
        429 => match http_error_num(err, "retry_after") {
            Some(secs) => format!("Слишком много попыток. Повторите через {secs} сек."),
            None => "Слишком много попыток. Повторите позже.".into(),
        },
        401 => {
            let text = json_error.unwrap_or_else(|| "Неверный логин или пароль".into());
            match http_error_num(err, "attempts_left") {
                Some(left) => {
                    let plural =
                        crate::widgets::plural(left as usize, "попытка", "попытки", "попыток");
                    format!("{text}. Осталось {plural}.")
                }
                None => text,
            }
        }
        503 => json_error.unwrap_or_else(|| "Логин на этом сервере не настроен.".into()),
        0 => err.to_string(),
        _ => json_error.unwrap_or_else(|| format!("Ошибка входа (HTTP {status})")),
    }
}

/// Человеческий текст ошибки загрузки списка проектов (#2416, ревью):
/// тем же приёмом, что вход, но формулировки про список, а не логин.
pub fn projects_error_text(err: &str) -> String {
    let (status, json_error) = http_error_parts(err);
    match status {
        503 => "Список проектов временно недоступен.".into(),
        404 => "Список проектов на этом сервере недоступен.".into(),
        0 => err.to_string(),
        _ => json_error.unwrap_or_else(|| format!("Ошибка загрузки списка (HTTP {status})")),
    }
}

/// Список слагов вики из ответа (#2414): поле `docs`.
pub fn parse_wiki_list(v: &Value) -> Vec<String> {
    v["docs"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|d| d.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// DTO чтения вики (#2414): fm режет и парсит сервер.
pub fn parse_wiki_doc(v: &Value) -> Result<crate::wiki::WikiDoc, String> {
    let slug = v["slug"].as_str().ok_or("wiki doc: нет slug")?;
    Ok(crate::wiki::WikiDoc {
        slug: slug.to_string(),
        title: v["title"].as_str().unwrap_or_default().to_string(),
        updated: v["updated"].as_str().unwrap_or_default().to_string(),
        body: v["body"].as_str().unwrap_or_default().to_string(),
        blob_sha: v["blob_sha"].as_str().unwrap_or_default().to_string(),
    })
}

/// Список публичного гайда (#2446): заголовок справочника и строки
/// без слага отбрасываются, как у соседних разборов.
pub fn parse_public_list(v: &Value) -> PublicListData {
    let docs = v["docs"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|d| {
                    let slug = d["slug"].as_str()?;
                    Some(crate::public::PublicEntry {
                        slug: slug.to_string(),
                        title: d["title"].as_str().unwrap_or_default().to_string(),
                        group: d["group"].as_str().unwrap_or_default().to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    PublicListData {
        guide_title: v["guide_title"].as_str().unwrap_or_default().to_string(),
        docs,
    }
}

/// Публичный документ (#2446): слаг обязателен, текст — как есть.
pub fn parse_public_doc(v: &Value) -> Result<crate::public::PublicDoc, String> {
    let slug = v["slug"].as_str().ok_or("public doc: нет slug")?;
    Ok(crate::public::PublicDoc {
        slug: slug.to_string(),
        title: v["title"].as_str().unwrap_or_default().to_string(),
        body: v["body"].as_str().unwrap_or_default().to_string(),
    })
}

/// Исход сохранения из ответа (#2414): slug и необязательное предупреждение.
pub fn parse_wiki_saved(v: &Value) -> WikiSaveOutcome {
    WikiSaveOutcome {
        slug: v["slug"].as_str().unwrap_or_default().to_string(),
        warning: v["warning"].as_str().map(str::to_string),
    }
}

/// Человеческий текст ошибки вики-эндпоинтов: поле `error` JSON-тела.
pub fn wiki_error_text(err: &str) -> String {
    let (status, json_error) = http_error_parts(err);
    match (status, json_error) {
        (409, Some(e)) => e,
        (_, Some(e)) if status != 0 => e,
        _ => err.to_string(),
    }
}

pub fn parse_board(v: &Value) -> Result<Vec<TaskRow>, String> {
    serde_json::from_value(v["tasks"].clone()).map_err(|e| format!("board: {e}"))
}

pub fn parse_card(v: &Value) -> Result<TaskCard, String> {
    serde_json::from_value(v.clone()).map_err(|e| e.to_string())
}

pub fn parse_goals(v: &Value) -> Result<Vec<GoalRow>, String> {
    serde_json::from_value(v["goals"].clone()).map_err(|e| format!("goals: {e}"))
}

pub fn parse_crons(v: &Value) -> Result<Vec<CronRow>, String> {
    serde_json::from_value(v["crons"].clone()).map_err(|e| format!("crons: {e}"))
}

pub fn parse_devices(v: &Value) -> Result<Vec<DeviceRow>, String> {
    serde_json::from_value(v["devices"].clone()).map_err(|e| format!("devices: {e}"))
}

/// Человеческий текст ошибки чтения списка устройств (#2415):
/// тем же приёмом, что список проектов (#2416).
pub fn devices_error_text(err: &str) -> String {
    let (status, json_error) = http_error_parts(err);
    match status {
        503 => "Список устройств временно недоступен.".into(),
        404 => "Список устройств на этом сервере недоступен.".into(),
        0 => err.to_string(),
        _ => json_error.unwrap_or_else(|| format!("Ошибка загрузки списка (HTTP {status})")),
    }
}

/// Человеческий текст ошибки мутации устройства (#2415): модалка
/// показывает его внутри окна, по кодам 400/404/409 — серверный
/// `error` JSON-тела, иначе своя формулировка статуса.
pub fn device_mutation_error_text(err: &str) -> String {
    let (status, json_error) = http_error_parts(err);
    match status {
        409 => json_error.unwrap_or_else(|| "Устройство с таким именем уже подключено.".into()),
        400 => json_error.unwrap_or_else(|| "Проверьте имя устройства и конфигурацию.".into()),
        404 => "Устройство уже не в списке.".into(),
        503 => "Список устройств временно недоступен.".into(),
        0 => err.to_string(),
        _ => json_error.unwrap_or_else(|| format!("Ошибка сохранения (HTTP {status})")),
    }
}

pub fn parse_connections(v: &Value) -> Result<Vec<ConnectionRow>, String> {
    serde_json::from_value(v["clients"].clone()).map_err(|e| format!("connections: {e}"))
}

pub fn parse_secrets(v: &Value) -> Result<Vec<SecretRow>, String> {
    serde_json::from_value(v["secrets"].clone()).map_err(|e| format!("secrets: {e}"))
}

/// Значение reveal-ответа (#2507): поле `value` обязательно строкой.
pub fn parse_secret_reveal(v: &Value) -> Result<String, String> {
    v["value"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "secrets: в ответе reveal нет value".to_string())
}

/// Человеческий текст ошибки чтения списка секретов (#2507):
/// тем же приёмом, что список устройств.
pub fn secrets_error_text(err: &str) -> String {
    let (status, json_error) = http_error_parts(err);
    match status {
        503 => "Список секретов временно недоступен.".into(),
        404 if err.contains("ui unavailable") => "Секреты на этом сервере недоступны.".into(),
        404 => json_error.unwrap_or_else(|| "Проект не найден.".into()),
        0 => err.to_string(),
        _ => json_error.unwrap_or_else(|| format!("Ошибка загрузки списка (HTTP {status})")),
    }
}

/// Человеческий текст ошибки мутации секрета (#2507): модалка
/// показывает его внутри окна; серверные тексты 400/404 — как пришли.
pub fn secret_mutation_error_text(err: &str) -> String {
    let (status, json_error) = http_error_parts(err);
    match status {
        400 => json_error.unwrap_or_else(|| "Проверьте имя и значение секрета.".into()),
        404 => json_error.unwrap_or_else(|| "Секрет уже не в списке.".into()),
        503 => "Хранилище секретов временно недоступно.".into(),
        0 => err.to_string(),
        _ => json_error.unwrap_or_else(|| format!("Ошибка сохранения (HTTP {status})")),
    }
}

/// Человеческий текст ошибок контура подключений (#2375): тело
/// сервера уже человеческое (таблица отказов S1), транспортная
/// строка — запасной вариант для не-HTTP сбоев.
pub fn connection_error_text(err: &str) -> String {
    let (status, json_error) = http_error_parts(err);
    match status {
        404 => json_error
            .filter(|e| e != "oauth unavailable")
            .unwrap_or_else(|| "Контур OAuth на этом сервере недоступен.".into()),
        0 => err.to_string(),
        _ => json_error.unwrap_or_else(|| format!("Ошибка OAuth клиентов (HTTP {status})")),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        device_mutation_error_text, devices_error_text, login_error_text, now_ms, parse_devices,
        parse_projects, parse_secret_reveal, parse_secrets, projects_error_text, relative_ru,
        secret_mutation_error_text, secrets_error_text, secrets_key_path, wiki_doc_path,
    };

    /// S4 #2508: давность карточки проекта — округление до целой
    /// единицы, отсутствующая метка — None (подпись пропускается).
    #[test]
    fn relative_ru_rounds_and_skips_empty() {
        let now = 1_800_000_000_000i64;
        assert_eq!(relative_ru(0, now), None);
        assert_eq!(
            relative_ru(now - 10_000, now).as_deref(),
            Some("только что")
        );
        assert_eq!(
            relative_ru(now - 90_000, now).as_deref(),
            Some("2 мин назад")
        );
        assert_eq!(
            relative_ru(now - 3 * 3_600_000, now).as_deref(),
            Some("3 ч назад")
        );
        assert_eq!(
            relative_ru(now - 2 * 86_400_000, now).as_deref(),
            Some("2 дн назад")
        );
        let _ = now_ms();
    }

    /// #2416: форма списка на клиенте — имя обязательно, описание
    /// по умолчанию пустое (конфиг-проекты до реестра #2424).
    #[test]
    fn parse_projects_shape() {
        let v = serde_json::json!({
            "projects": [
                {"name": "uwuwu", "description": ""},
                {"name": "foilcap", "description": "Второй контур"},
                {"description": "без имени"}
            ]
        });
        let rows = parse_projects(&v);
        assert_eq!(rows.len(), 2, "строка без имени отброшена: {rows:?}");
        assert_eq!(rows[0].name, "uwuwu");
        assert_eq!(rows[1].description, "Второй контур");
        assert_eq!(parse_projects(&serde_json::json!({})).len(), 0);
    }

    /// #2414 ревью Low-1: сегменты слага кодируются по отдельности,
    /// разделители и обычные символы не трогаются.
    #[test]
    fn wiki_doc_path_encodes_segments() {
        assert_eq!(
            wiki_doc_path("Projects/uwuwu/Guide"),
            "/api/wiki/docs/Projects/uwuwu/Guide"
        );
        assert_eq!(
            wiki_doc_path("Projects/uwuwu/Что? #1"),
            "/api/wiki/docs/Projects/uwuwu/%D0%A7%D1%82%D0%BE%3F%20%231"
        );
    }

    /// #2507: пути секретов кодируют ключ сегментом, список без
    /// значений по форме, тексты ошибок — по статусам.
    #[test]
    fn secrets_paths_parse_and_error_texts() {
        assert_eq!(
            secrets_key_path("uwuwu", "пароль-стенда"),
            "/api/projects/uwuwu/secrets/%D0%BF%D0%B0%D1%80%D0%BE%D0%BB%D1%8C-%D1%81%D1%82%D0%B5%D0%BD%D0%B4%D0%B0"
        );
        let rows = parse_secrets(&serde_json::json!({
            "secrets": [{"key": "k1", "description": "d"}, {"key": "k2", "description": null}]
        }))
        .expect("форма списка");
        assert_eq!(rows[0].description.as_deref(), Some("d"));
        assert_eq!(rows[1].description, None);
        assert_eq!(
            parse_secret_reveal(&serde_json::json!({ "value": "v" })).unwrap(),
            "v"
        );
        assert!(parse_secret_reveal(&serde_json::json!({})).is_err());
        assert_eq!(
            secrets_error_text("HTTP 503: {}"),
            "Список секретов временно недоступен."
        );
        assert_eq!(
            secret_mutation_error_text("HTTP 400: {\"error\":\"плохой ключ\"}"),
            "плохой ключ"
        );
    }

    /// #2416: человеческие тексты ошибок обоих экранов по статусам
    /// и JSON-`error` тела; не-HTTP строка проходит как есть.
    #[test]
    fn human_error_texts_by_status() {
        assert_eq!(
            login_error_text("HTTP 401: {\"error\":\"Неверный логин или пароль\"}"),
            "Неверный логин или пароль"
        );
        // #2531 S5: остаток попыток из attempts_left, пауза из retry_after.
        assert_eq!(
            login_error_text(
                "HTTP 401: {\"error\":\"Неверный логин или пароль\",\"attempts_left\":1}"
            ),
            "Неверный логин или пароль. Осталось 1 попытка."
        );
        assert_eq!(
            login_error_text("HTTP 429: {\"error\":\"rate limited\",\"retry_after\":900}"),
            "Слишком много попыток. Повторите через 900 сек."
        );
        assert!(login_error_text("HTTP 429: {\"error\":\"rate limited\"}")
            .contains("Слишком много попыток"));
        assert_eq!(
            projects_error_text("HTTP 503: ui unavailable in memory mode"),
            "Список проектов временно недоступен."
        );
        assert_eq!(
            projects_error_text("HTTP 404: ui unavailable in memory mode"),
            "Список проектов на этом сервере недоступен."
        );
        assert_eq!(projects_error_text("сеть недоступна"), "сеть недоступна");
    }

    /// #2415: форма списка устройств и тексты ошибок чтения/мутаций
    /// по кодам; дубль имени (409) — серверный `error` как есть.
    #[test]
    fn devices_parse_and_error_texts() {
        let v = serde_json::json!({
            "devices": [
                {"id": 3, "name": "worker-gpu-02", "spec": "Ubuntu 24.04 · 32 GB RAM", "online": true, "last_seen_ms": 1800000000000_i64},
                {"id": 2, "name": "dev-thinkpad", "spec": "Arch Linux", "online": false, "last_seen_ms": 1}
            ]
        });
        let rows = parse_devices(&v).expect("форма списка устройств");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "worker-gpu-02");
        assert!(rows[0].online && !rows[1].online);
        assert_eq!(
            devices_error_text("HTTP 503: ui unavailable in memory mode"),
            "Список устройств временно недоступен."
        );
        assert_eq!(
            devices_error_text("HTTP 404: ui unavailable in memory mode"),
            "Список устройств на этом сервере недоступен."
        );
        assert_eq!(
            device_mutation_error_text(
                "HTTP 409: {\"error\":\"Устройство с таким именем уже подключено.\"}"
            ),
            "Устройство с таким именем уже подключено."
        );
        assert_eq!(
            device_mutation_error_text("HTTP 404: устройство #7"),
            "Устройство уже не в списке."
        );
        assert!(device_mutation_error_text("HTTP 400: {}").contains("Проверьте имя устройства"));
    }
}
