//! Конфиг uwuwu-server: TOML-файл (политики/проекты) + env-секреты.
//! Нативные ошибки загрузки. Порт из TOML-структур в TickPlan — внизу.

use serde::Deserialize;
use std::collections::HashMap;
use std::path::PathBuf;
use uwuwu_domain::{PeakWindow, SpawnPolicy};
use uwuwu_usecase::{BoardPlan, Mode, TickPlan};

pub const ENV_CONFIG: &str = "UWUWU_SERVER_CONFIG";
pub const ENV_GH_TOKEN: &str = "GH_TOKEN";
pub const ENV_OPENCODE_PASSWORD: &str = "UWUWU_OPENCODE_PASSWORD";
pub const ENV_BEARER: &str = "UWUWU_SERVER_BEARER";
pub const ENV_STATE_PATH: &str = "UWUWU_SERVER_STATE";
pub const ENV_MODE: &str = "UWUWU_SERVER_MODE";
pub const ENV_OPENCODE_GATE: &str = "UWUWU_OPENCODE_GATE";
pub const ENV_DATABASE_URL: &str = "DATABASE_URL";
/// Gitea-инстансы PR-гейта: «host=token,host=token» (#1269); нет/пусто —
/// Gitea-PR ждут владельца в Review (Foreign), деплой не ломается.
pub const ENV_GITEA_TOKENS: &str = "GITEA_TOKENS";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModeCfg {
    Observe,
    Live,
}

#[derive(Debug, Clone, Deserialize)]
pub struct HubCfg {
    pub repo: String,
    /// "github" (деф.) | "memory" — мок-хаб для E2E-стенда без GitHub.
    #[serde(default = "default_hub_driver")]
    pub driver: String,
}

fn default_hub_driver() -> String {
    "github".into()
}

fn default_session_page_limit() -> usize {
    1000
}

fn default_session_max_pages() -> usize {
    100
}

fn default_gate_http_timeout_secs() -> u64 {
    20
}

fn default_stale_update_ms() -> u64 {
    1_800_000
}

fn default_poll_limit() -> usize {
    5
}

fn default_user_msg_poll_ms() -> u64 {
    3000
}

fn default_list_limit() -> usize {
    10
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutorCfg {
    pub name: String,
    pub url: String,
    /// Пагинация списка сессий и HTTP-таймаут гейта опенкода (#2318 S1:
    /// переехали из [bots] — потребитель executor-клиент). Дефолты —
    /// продовые величины; в канон-конфигах значения заданы явно.
    #[serde(default = "default_session_page_limit")]
    pub session_page_limit: usize,
    #[serde(default = "default_session_max_pages")]
    pub session_max_pages: usize,
    #[serde(default = "default_gate_http_timeout_secs")]
    pub gate_http_timeout_secs: u64,
    /// Свежесть sighting'а union-скана (executor-клиент, #2318 S1).
    #[serde(default = "default_stale_update_ms")]
    pub stale_update_ms: u64,
    /// Поллинг passive-сессий и лимиты листингов (executor-клиент, #2318 S1).
    #[serde(default = "default_poll_limit")]
    pub poll_limit: usize,
    #[serde(default = "default_user_msg_poll_ms")]
    pub user_msg_poll_ms: u64,
    #[serde(default = "default_list_limit")]
    pub list_limit: usize,
    /// Назначение алиасов агентам: имя агента (+ "default" для bootstrap)
    /// → имя алиаса flash/common/smart. Единственный носитель — [executor].
    pub models: HashMap<String, String>,
    /// Алиасы flash/common/smart → raw-модель. Единственный носитель — [executor].
    pub model_aliases: HashMap<String, String>,
}

/// Дополнительный именованный исполнитель ([[executors]]): подмножество
/// полей дефолтного — карта моделей у именованных не вводится: сервер
/// кладёт модель в тело спавна из карты `[executor.models]` (#1154).
#[derive(Debug, Clone, Deserialize)]
pub struct NamedExecutorCfg {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct PeakCfg {
    pub enabled: bool,
    pub start_min: u32,
    pub end_min: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PolicyCfg {
    pub cup: usize,
    pub peak: PeakCfg,
}

/// Инцидент-сигнализация сталл-детекта (#1281): массовость эскалаций за
/// окно — один ТГ-сигнал владельцу. Секция отсутствует — off (safe default).
#[derive(Debug, Clone, Deserialize)]
pub struct NotifyCfg {
    /// Имя env-переменной с токеном ТГ-бота (само значение — env, не конфиг).
    pub tg_token_env: String,
    /// Chat id получателя сигналов.
    pub tg_chat_id: i64,
    /// Таймаут HTTP-клиента ТГ (#2318 S1: переехал из [bots] — клиент
    /// сигнализации его единственный потребитель). Дефолт — продовая
    /// величина 35с; секции [notify] нет — сигнализация off, значение
    /// снапшота берётся из DEFAULT_TG_HTTP_TIMEOUT_SECS.
    #[serde(default = "default_tg_http_timeout_secs")]
    pub tg_http_timeout_secs: u64,
}

/// Продовая величина таймаута ТГ-клиента (была [bots] tg_http_timeout_secs).
pub const DEFAULT_TG_HTTP_TIMEOUT_SECS: u64 = 35;

fn default_tg_http_timeout_secs() -> u64 {
    DEFAULT_TG_HTTP_TIMEOUT_SECS
}

/// Проба квоты подписки провайдера моделей (#1477): гейт лимитной тишины
/// сталл-детекта. Секция отсутствует — off (safe default). Привязка к
/// провайдеру — только конфигом (требование владельца 23.11.2026:
/// «запаковать за трейты») — ядро конвейера видит трейт QuotaProbe.
#[derive(Debug, Clone, Deserialize)]
pub struct QuotaCfg {
    /// База лимит-эндпоинта (без хвостового слэша).
    pub base_url: String,
    /// Путь лимит-эндпоинта.
    #[serde(default = "default_quota_path")]
    pub path: String,
    /// Имя env-переменной с ключом провайдера (секрет — env, не конфиг).
    pub api_key_env: String,
    /// Провайдер подписки в форме `provider` из `provider/id` модели
    /// (#2271 срез F): гейт ставит лимитную паузу только строкам этапа
    /// этого провайдера. Обязателен при включённой секции — без него
    /// гейт молча паузил чужие модели (#2244, 34 тика).
    pub provider: String,
}

fn default_quota_path() -> String {
    "/api/monitor/usage/quota/limit".into()
}

/// OAuth 2.1 для MCP-клиентов (#1814): issuer и resource — канон сети,
/// секрет — env, не конфиг. Секция отсутствует — OAuth выключен.
#[derive(Debug, Clone, Deserialize)]
pub struct OauthCfg {
    /// Канонический issuer AS (https; http — только loopback для стенда).
    pub issuer: String,
    /// Канонический URL MCP-ресурса (тот же origin, что issuer).
    pub resource: String,
    /// Имя env-переменной с паролем владельца для /oauth/login.
    #[serde(default = "default_oauth_password_env")]
    pub password_env: String,
    /// Скоупы из фиксированного списка (дефолт — только mcp:tools).
    #[serde(default = "default_oauth_scopes")]
    pub scopes: Vec<String>,
    /// Лимитер POST /register: попыток за окно (дефолт 10/15).
    #[serde(default = "default_oauth_limit")]
    pub register_limit: u32,
    #[serde(default = "default_oauth_window_min")]
    pub register_window_min: u64,
    /// Лимитер POST /oauth/login: попыток за окно на IP (дефолт 10/15).
    #[serde(default = "default_oauth_limit")]
    pub login_limit: u32,
    #[serde(default = "default_oauth_window_min")]
    pub login_window_min: u64,
    /// TTL регистраций без единой авторизации, сутки (дефолт 30).
    #[serde(default = "default_oauth_client_ttl_days")]
    pub client_ttl_days: u64,
}

/// Имя env с паролем владельца: значение ставит владелец, в доке —
/// только имя (канон секретов, #1814).
pub const DEFAULT_OAUTH_PASSWORD_ENV: &str = "UWUWU_OAUTH_LOGIN_PASSWORD";
/// Фиксированный список скоупов OAuth (#1814): конфиг обязан быть
/// подмножеством, лишнее — громкий старт, а не тихий отказ клиентам.
pub const OAUTH_SCOPES: &[&str] = &["mcp:tools"];
/// Канонический скоуп MCP-ресурса: гейт /mcp требует его наличия.
pub const OAUTH_SCOPE_MCP: &str = "mcp:tools";
/// Кап постоянных регистраций DCR (#1814): только новые записи;
/// при достижении — пустой 500 с событием, сброс — по ранбуку.
pub const OAUTH_CLIENT_CAP: usize = 100;

fn default_oauth_password_env() -> String {
    DEFAULT_OAUTH_PASSWORD_ENV.into()
}

fn default_oauth_scopes() -> Vec<String> {
    vec![OAUTH_SCOPE_MCP.into()]
}

fn default_oauth_limit() -> u32 {
    10
}

fn default_oauth_window_min() -> u64 {
    15
}

fn default_oauth_client_ttl_days() -> u64 {
    30
}

/// Автокомпакт вечных сессий ботов (#1221, ADR-082): нативный compact
/// по idle-политике в тике супервизора. Секция отсутствует — механика
/// off (safe default, откат = снять секцию); провенанс дефолтов:
/// idle 4ч и 40% — числа владельца (постановка 05.11 в ADR-082),
/// коулдаун 1ч — реализация ADR-082 (ревью L3 #1221).
#[derive(Debug, Clone, Deserialize)]
pub struct CompactCfg {
    /// Неактивность ≥ этого числа минут (ms-порог — 60_000×).
    #[serde(default = "default_compact_idle_min")]
    pub idle_min: u64,
    /// Занятость окна контекста ≥ этого % лимита модели.
    #[serde(default = "default_compact_min_context_pct")]
    pub min_context_pct: f64,
    /// Не чаще раза в это число минут (адмиссия — метка state ДО POST).
    #[serde(default = "default_compact_cooldown_min")]
    pub cooldown_min: u64,
}

fn default_compact_idle_min() -> u64 {
    240
}

fn default_compact_min_context_pct() -> f64 {
    40.0
}

fn default_compact_cooldown_min() -> u64 {
    60
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProjectCfg {
    pub name: String,
    /// Доска/репозиторий/чекаут/env — все четыре либо заданы (проект
    /// конвейера), либо все пусты (запись-владелец бакета секретов без
    /// доски и спавнов, #1892 NFT-4); смешанный набор — отказ старта.
    #[serde(default)]
    pub board: Option<String>,
    #[serde(default)]
    pub repo: Option<String>,
    /// Мастер-чекаут проекта на исполнителе (cwd bootstrap-сессии).
    #[serde(default)]
    pub checkout: Option<String>,
    /// Корень env задач на исполнителе (~/agents-env).
    #[serde(default)]
    pub env_root: Option<String>,
    /// Исполнитель проекта: имя из [[executors]] или дефолтного
    /// [executor]; None/пусто — дефолтный (#1203).
    pub executor: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    pub mode: ModeCfg,
    #[serde(default = "default_poll")]
    pub poll_sec: u64,
    /// Клин холодного ящика (#1293): терминальные строки, закрытые
    /// строго старше этого числа суток, архивируются sidecar-тиком.
    /// 0 = клин выключен (дефолт кода; боевой конфиг — санкция владельца
    /// «старше недели»).
    #[serde(default)]
    pub sweep_days: u32,
    /// env-gc (#1431): снос env терминальных строк, чей issue закрыт
    /// строго старше этого числа часов (боевой 1 = «строго больше 1 ч»).
    /// 0 = выключен (дефолт кода — kill-switch).
    #[serde(default)]
    pub env_gc_hours: u32,
    /// observe-гейт env-gc (#1431, срез 4 плана): кандидаты в лог,
    /// команд нет — флип в false после пробы. Дефолт true (safe default:
    /// деструктивная механика стартует только наблюдением).
    #[serde(default = "default_true")]
    pub env_gc_observe: bool,
    #[serde(default = "default_port")]
    port: u16,
    pub hub: HubCfg,
    pub executor: ExecutorCfg,
    /// Дополнительные именованные исполнители (#1203); пусто — один
    /// дефолтный исполнитель, как раньше.
    #[serde(default)]
    pub executors: Vec<NamedExecutorCfg>,
    pub policy: PolicyCfg,
    pub project: Vec<ProjectCfg>,
    /// ТГ-сигнализация инцидентов сталл-детекта (#1281); нет секции — off.
    #[serde(default)]
    pub notify: Option<NotifyCfg>,
    /// Автокомпакт вечных сессий ботов (#1221); нет секции — off.
    #[serde(default)]
    pub compact: Option<CompactCfg>,
    /// Проба квоты подписки провайдера (#1477); нет секции — off.
    #[serde(default)]
    pub quota: Option<QuotaCfg>,
    /// OAuth 2.1 для MCP-клиентов (#1814); нет секции — off, поведение
    /// сети как раньше. Секция есть, а env с паролем пуст — громкий
    /// отказ старта (канон секретов, как [notify]/[quota]).
    #[serde(default)]
    pub oauth: Option<OauthCfg>,
    /// Операционные значения рантайма (uwuwu#1798): единый типизированный
    /// источник. Секции обязательны в загружаемом файле — отсутствие или
    /// лишний ключ дают отказ старта с именем (`deny_unknown_fields`).
    pub search: SearchCfg,
    /// Слой PostgreSQL вики и поиска (uwuwu#2216).
    pub db: DbCfg,
    pub pipeline: PipelineCfg,
    pub api: ApiCfg,
    pub github: GithubCfg,
    pub blob: BlobCfg,
    pub bots: BotsCfg,
    /// Хранилище секретов (#1892): секции нет — `secret_*` тулы отвечают
    /// громким отказом, сервер работает; тихого фолбэка на env/доки нет.
    #[serde(default)]
    pub secrets: Option<SecretsCfg>,
}

/// Хранилище секретов на redb (#1892): файл рядом со state.json на volume.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretsCfg {
    /// Размер кэша redb в байтах: боевой канон — 16 МиБ (16777216, слово
    /// владельца 09.12.2026); дефолт redb 1 GiB не принимается.
    pub cache_size_bytes: usize,
}

/// Слой PostgreSQL (uwuwu#2216): пул и таймауты db.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DbCfg {
    pub pool_size: usize,
    pub connect_timeout_secs: u64,
    pub statement_timeout_ms: u64,
    pub lock_timeout_secs: u64,
}

/// Поиск и эмбеддинги: единственный носитель значений — `[search]` TOML.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchCfg {
    pub semantic_sync_budget: usize,
    pub embed_model: String,
    pub embed_dims: usize,
    pub embed_batch: usize,
    pub connect_secs: u64,
    pub query_total_secs: u64,
    pub batch_total_secs: u64,
    pub chunk_chars: usize,
    pub digest_chars: usize,
    pub recent_issues_cap: usize,
    pub query_overfetch_factor: usize,
    pub sync_backoff_ms: u64,
}

/// Значения конвейера: капы, пороги, таймауты, окна.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PipelineCfg {
    pub peak_provider: String,
    pub sweep_batch_cap: usize,
    pub budget_floor: u64,
    pub env_gc_batch_cap: usize,
    pub env_gc_verdict_deadline_ms: u64,
    pub env_gc_bootstrap_delete_attempts: u32,
    pub clean_batch_cap: usize,
    pub slot_session_live_ms: u64,
    pub review_round_cap: u32,
    pub clean_journal_cap: usize,
    pub spawn_cooldown_ms: u64,
    pub stall_silence_ms: u64,
    pub stall_ping_every_ms: u64,
    pub stall_max_pings: u32,
    pub stall_soft_silence_ms: u64,
    pub stall_soft_every_ms: u64,
    pub stall_job_horizon_ms: u64,
    pub probe_degrade_min_rows: usize,
    pub session_lost_escalate_after: u32,
    pub limit_signal_threshold: usize,
    pub limit_signal_cooldown_ms: u64,
    pub analyst_wave_cooldown_ms: u64,
    pub analyst_cycle_limit: u32,
    pub analyst_review_cooldown_ms: u64,
    pub dreamer_idle_ms: u64,
    pub cron_dir: String,
    pub cron_run_silence_ms: u64,
    pub cron_late_fire_window_ms: u64,
    pub incident_threshold: usize,
    pub incident_window_ms: u64,
    pub incident_cooldown_ms: u64,
    pub executor_unavailable_threshold: usize,
    pub executor_unavailable_window_ms: u64,
    pub executor_unavailable_cooldown_ms: u64,
    pub task_env_command_budget_ms: u64,
    pub verify_attempts: usize,
    pub verify_pause_ms: u64,
    pub state_cap: usize,
    pub spawns_max_per_hour: usize,
    pub spawn_budget_window_ms: u64,
    pub memory_snapshot_period_ms: u64,
    pub sidecar_timeout_ms: u64,
    pub task_env_gc_script: String,
    /// Вопросы агентов роли задачи (#2007): выключатель прохода доставки.
    /// Тулы при выключенном механизме честно отказывают (`task_answer`
    /// работает — заданный вопрос надо закрывать).
    pub questions_enabled: bool,
    /// Кап вопросов на пару (строка × роль) за раунд стадии.
    pub questions_round_cap: u32,
    /// TTL вопроса: исход «ответа нет» и снятие подавления пинга.
    pub questions_ttl_ms: u64,
}

/// MCP-слой и карточки задач.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiCfg {
    pub default_project: String,
    pub card_comments: usize,
    pub section_guard_floor: usize,
    pub title_max_chars: usize,
    pub goal_gist_glyphs: usize,
    pub person_slug: String,
    pub post_retention_days: u64,
}

/// REST-клиенты GitHub/Gitea.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GithubCfg {
    pub http_timeout_secs: u64,
    pub page_size: usize,
    pub max_pages: usize,
    pub verify_gql_attempts: usize,
    pub verify_gql_pause_ms: u64,
    pub transport_retry_pause_ms: u64,
    pub transport_retry_attempts: u32,
    pub item_pages: usize,
    pub items_ttl_secs: u64,
    pub meta_ttl_secs: u64,
    pub status_ttl_secs: u64,
    pub snap_cache_ttl_secs: u64,
    pub status_cache_ttl_secs: u64,
    pub gql_backoff_secs: u64,
    pub gql_budget_low: u64,
    pub rest_per_page: usize,
    /// Точный поиск по вике (#2053): таймаут загрузки и общий дедлайн
    /// вызова — секунды; капы — доки и байты текста `.md`.
    pub docs_grep_timeout_secs: u64,
    pub docs_grep_deadline_secs: u64,
    pub docs_grep_docs_cap: usize,
    pub docs_grep_text_cap_bytes: usize,
}

/// Blob-канал (Tigris/S3).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlobCfg {
    pub max_bytes: usize,
    pub presign_ttl_secs: u64,
    pub presign_put_ttl_secs: u64,
    pub put_sign_ttl_secs: u64,
    /// Потолок нормализации имени файла (#2318 S1: переехал из [bots] —
    /// потребитель blob-канал). Дефолт — продовая величина 120.
    #[serde(default = "default_asset_name_max_bytes")]
    pub asset_name_max_bytes: usize,
}

fn default_asset_name_max_bytes() -> usize {
    120
}

/// Боты и опенкод-клиент.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BotsCfg {
    pub tg_poll_sec: u64,
    pub retry_pause_ms: u64,
    pub guard_backoff_base_ms: u64,
    pub guard_backoff_cap_ms: u64,
    pub guard_healthy_ms: u64,
    pub reply_cap_ms: u64,
    pub reply_poll_ms: u64,
    pub chunk_reply_chars: usize,
    pub bot_debounce_ms: u64,
}

fn default_poll() -> u64 {
    180
}

fn default_true() -> bool {
    true
}

fn default_port() -> u16 {
    8090
}

/// Секреты из env: отсутствующий секрет — честная ошибка старта.
#[derive(Debug, Clone)]
pub struct Secrets {
    pub gh_token: String,
    pub opencode_password: Option<String>,
    /// Гейт публичного опенкода: значение Cookie-хедера целиком
    /// (oc_gate=<hash>) — эндпоинт за Caddy-заглушкой.
    pub opencode_gate_cookie: Option<String>,
    /// Gitea-токены PR-гейта: host → token (#1269).
    pub gitea_tokens: HashMap<String, String>,
    pub bearer: String,
    /// Пароль владельца для /oauth/login (#1814): Some — секция [oauth]
    /// есть и env задан; None — OAuth выключен, страница логина 404.
    pub oauth_login_password: Option<String>,
    /// PostgreSQL вики и поиска (uwuwu#2216): Some вне memory-драйвера.
    pub database_url: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("чтение конфига {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("парсинг конфига {path}: {source}")]
    Parse {
        path: PathBuf,
        source: toml::de::Error,
    },
    #[error("конфиг: {0}")]
    Validation(String),
}

impl Config {
    /// Режим: env UWUWU_SERVER_MODE (observe|live) > TOML mode.
    /// Флип конвейера в прод — переменной Railway, без пересборки образа.
    pub fn mode(&self) -> ModeCfg {
        match std::env::var(ENV_MODE)
            .ok()
            .filter(|v| !v.is_empty())
            .as_deref()
        {
            Some("live") => ModeCfg::Live,
            Some("observe") => ModeCfg::Observe,
            _ => self.mode,
        }
    }

    /// Порт: env PORT (Railway) > TOML port > дефолт.
    pub fn port(&self) -> u16 {
        std::env::var("PORT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(self.port)
    }

    pub fn load(path: &std::path::Path) -> Result<Self, ConfigError> {
        let raw = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        let cfg: Config = toml::from_str(&raw).map_err(|source| ConfigError::Parse {
            path: path.to_path_buf(),
            source,
        })?;
        cfg.validate()?;
        cfg.validate_runtime()?;
        // Общий конфиг процесса устанавливается только после успешной
        // проверки: отклонённый файл не должен менять поведение соседних
        // тестов/вызовов (uwuwu#1726).
        uwuwu_usecase::runtime_values::init(cfg.snapshot());
        Ok(cfg)
    }

    /// Типизированный снимок значений для глубинных потребителей — из
    /// загруженного и проверенного `Config`, без второго(raw) слоя.
    fn snapshot(&self) -> uwuwu_usecase::RuntimeValues {
        uwuwu_usecase::RuntimeValues {
            poll_sec: self.poll_sec,
            verify_attempts: self.pipeline.verify_attempts,
            verify_pause_ms: self.pipeline.verify_pause_ms,
            clean_cap: self.pipeline.clean_batch_cap,
            spawns_max_per_hour: self.pipeline.spawns_max_per_hour,
            sidecar_timeout_ms: self.pipeline.sidecar_timeout_ms,
            default_project: self.api.default_project.clone(),
            card_comments: self.api.card_comments,
            section_guard_floor: self.api.section_guard_floor,
            person_slug: self.api.person_slug.clone(),
            http_timeout_secs: self.github.http_timeout_secs,
            page_size: self.github.page_size,
            max_pages: self.github.max_pages,
            gql_budget_low: self.github.gql_budget_low,
            session_page_limit: self.executor.session_page_limit,
            session_max_pages: self.executor.session_max_pages,
            gate_http_timeout_secs: self.executor.gate_http_timeout_secs,
            tg_poll_sec: self.bots.tg_poll_sec,
            retry_pause_ms: self.bots.retry_pause_ms,
            tg_http_timeout_secs: self
                .notify
                .as_ref()
                .map_or(DEFAULT_TG_HTTP_TIMEOUT_SECS, |n| n.tg_http_timeout_secs),
            guard_backoff_base_ms: self.bots.guard_backoff_base_ms,
            guard_backoff_cap_ms: self.bots.guard_backoff_cap_ms,
            guard_healthy_ms: self.bots.guard_healthy_ms,
            reply_cap_ms: self.bots.reply_cap_ms,
            reply_poll_ms: self.bots.reply_poll_ms,
            bot_debounce_ms: self.bots.bot_debounce_ms,
            semantic_sync_budget: self.search.semantic_sync_budget,
            embed_model: self.search.embed_model.clone(),
            embed_dims: self.search.embed_dims,
            embed_batch: self.search.embed_batch,
            connect_secs: self.search.connect_secs,
            query_total_secs: self.search.query_total_secs,
            batch_total_secs: self.search.batch_total_secs,
            sync_backoff_ms: self.search.sync_backoff_ms,
            chunk_chars: self.search.chunk_chars,
            digest_chars: self.search.digest_chars,
            recent_issues_cap: self.search.recent_issues_cap,
            query_overfetch_factor: self.search.query_overfetch_factor,
            db_pool_size: self.db.pool_size,
            db_connect_timeout_secs: self.db.connect_timeout_secs,
            db_statement_timeout_ms: self.db.statement_timeout_ms,
            db_lock_timeout_secs: self.db.lock_timeout_secs,
            slot_session_live_ms: self.pipeline.slot_session_live_ms,
            review_round_cap: self.pipeline.review_round_cap,
            clean_journal_cap: self.pipeline.clean_journal_cap,
            spawn_cooldown_ms: self.pipeline.spawn_cooldown_ms,
            stall_silence_ms: self.pipeline.stall_silence_ms,
            stall_ping_every_ms: self.pipeline.stall_ping_every_ms,
            stall_max_pings: self.pipeline.stall_max_pings,
            stall_soft_silence_ms: self.pipeline.stall_soft_silence_ms,
            stall_soft_every_ms: self.pipeline.stall_soft_every_ms,
            stall_job_horizon_ms: self.pipeline.stall_job_horizon_ms,
            probe_degrade_min_rows: self.pipeline.probe_degrade_min_rows,
            session_lost_escalate_after: self.pipeline.session_lost_escalate_after,
            limit_signal_threshold: self.pipeline.limit_signal_threshold,
            limit_signal_cooldown_ms: self.pipeline.limit_signal_cooldown_ms,
            analyst_wave_cooldown_ms: self.pipeline.analyst_wave_cooldown_ms,
            analyst_cycle_limit: self.pipeline.analyst_cycle_limit,
            analyst_review_cooldown_ms: self.pipeline.analyst_review_cooldown_ms,
            dreamer_idle_ms: self.pipeline.dreamer_idle_ms,
            cron_dir: self.pipeline.cron_dir.clone(),
            cron_run_silence_ms: self.pipeline.cron_run_silence_ms,
            cron_late_fire_window_ms: self.pipeline.cron_late_fire_window_ms,
            incident_threshold: self.pipeline.incident_threshold,
            incident_window_ms: self.pipeline.incident_window_ms,
            incident_cooldown_ms: self.pipeline.incident_cooldown_ms,
            executor_unavailable_threshold: self.pipeline.executor_unavailable_threshold,
            executor_unavailable_window_ms: self.pipeline.executor_unavailable_window_ms,
            executor_unavailable_cooldown_ms: self.pipeline.executor_unavailable_cooldown_ms,
            task_env_command_budget_ms: self.pipeline.task_env_command_budget_ms,
            state_cap: self.pipeline.state_cap,
            spawn_budget_window_ms: self.pipeline.spawn_budget_window_ms,
            memory_snapshot_period_ms: self.pipeline.memory_snapshot_period_ms,
            title_max_chars: self.api.title_max_chars,
            goal_gist_glyphs: self.api.goal_gist_glyphs,
            post_retention_days: self.api.post_retention_days,
            verify_gql_attempts: self.github.verify_gql_attempts,
            verify_gql_pause_ms: self.github.verify_gql_pause_ms,
            transport_retry_pause_ms: self.github.transport_retry_pause_ms,
            transport_retry_attempts: self.github.transport_retry_attempts,
            item_pages: self.github.item_pages,
            items_ttl_secs: self.github.items_ttl_secs,
            meta_ttl_secs: self.github.meta_ttl_secs,
            status_ttl_secs: self.github.status_ttl_secs,
            snap_cache_ttl_secs: self.github.snap_cache_ttl_secs,
            status_cache_ttl_secs: self.github.status_cache_ttl_secs,
            gql_backoff_secs: self.github.gql_backoff_secs,
            rest_per_page: self.github.rest_per_page,
            docs_grep_timeout_secs: self.github.docs_grep_timeout_secs,
            docs_grep_deadline_secs: self.github.docs_grep_deadline_secs,
            docs_grep_docs_cap: self.github.docs_grep_docs_cap,
            docs_grep_text_cap_bytes: self.github.docs_grep_text_cap_bytes,
            asset_name_max_bytes: self.blob.asset_name_max_bytes,
            chunk_reply_chars: self.bots.chunk_reply_chars,
            user_msg_poll_ms: self.executor.user_msg_poll_ms,
            stale_update_ms: self.executor.stale_update_ms,
            poll_limit: self.executor.poll_limit,
            list_limit: self.executor.list_limit,
            questions_enabled: self.pipeline.questions_enabled,
            questions_round_cap: self.pipeline.questions_round_cap,
            questions_ttl_ms: self.pipeline.questions_ttl_ms,
        }
    }

    /// Обязательность секций рантайма (uwuwu#1798): секции — не `Option`,
    /// отсутствие поля ловит serde с именем, лишний ключ — deny_unknown_fields.
    /// Здесь проверяются состав карт, нуль-семантика и коридоры.
    /// Старт-проверки по секциям конфига; отказ называет ключ и секцию.
    fn validate_runtime(&self) -> Result<(), ConfigError> {
        self.validate_executor()?;
        self.validate_pipeline()?;
        self.validate_search()?;
        self.validate_db()?;
        self.validate_api()?;
        self.validate_github()?;
        self.validate_bots()?;
        self.validate_blob()?;
        self.validate_notify()?;
        Ok(())
    }

    fn validate_executor(&self) -> Result<(), ConfigError> {
        // (#2318 S1): переехавшие из [bots] величины executor-клиента —
        // ноль здесь не легален ни в одной.
        for (name, ok) in [
            ("session_page_limit", self.executor.session_page_limit > 0),
            ("session_max_pages", self.executor.session_max_pages > 0),
            (
                "gate_http_timeout_secs",
                self.executor.gate_http_timeout_secs > 0,
            ),
            ("stale_update_ms", self.executor.stale_update_ms > 0),
            ("poll_limit", self.executor.poll_limit > 0),
            ("user_msg_poll_ms", self.executor.user_msg_poll_ms > 0),
            ("list_limit", self.executor.list_limit > 0),
        ] {
            if !ok {
                return Err(ConfigError::Validation(format!(
                    "[executor] {name} должен быть > 0"
                )));
            }
        }
        // Карты моделей: единственный носитель — [executor]. Полнота по
        // алиасам/агентам и отказ на лишние ключи — здесь, с именем ключа.
        let aliases = &self.executor.model_aliases;
        let mut extra_aliases: Vec<&str> = aliases
            .keys()
            .map(String::as_str)
            .filter(|k| !["flash", "common", "smart"].contains(k))
            .collect();
        extra_aliases.sort_unstable();
        if let Some(key) = extra_aliases.first() {
            return Err(ConfigError::Validation(format!(
                "[executor.model_aliases].{key}: лишний алиас"
            )));
        }
        for key in ["flash", "common", "smart"] {
            if !aliases.contains_key(key) {
                return Err(ConfigError::Validation(format!(
                    "[executor.model_aliases].{key}: нет алиаса"
                )));
            }
        }
        let models = &self.executor.models;
        let mut allowed: Vec<&str> = [
            uwuwu_usecase::agent_name(uwuwu_domain::Agent::Developer),
            uwuwu_usecase::agent_name(uwuwu_domain::Agent::PlanReviewer),
            uwuwu_usecase::agent_name(uwuwu_domain::Agent::CodeQualityReviewer),
            uwuwu_usecase::agent_name(uwuwu_domain::Agent::Tester),
            uwuwu_usecase::agent_name(uwuwu_domain::Agent::TestReviewer),
            uwuwu_usecase::agent_name(uwuwu_domain::Agent::Analyst),
            uwuwu_usecase::agent_name(uwuwu_domain::Agent::AnalystReviewer),
            uwuwu_usecase::agent_name(uwuwu_domain::Agent::Dreamer),
            "default",
        ]
        .to_vec();
        allowed.sort_unstable();
        let mut extra_models: Vec<&str> = models
            .keys()
            .map(String::as_str)
            .filter(|k| !allowed.iter().any(|a| a == k))
            .collect();
        extra_models.sort_unstable();
        if let Some(key) = extra_models.first() {
            return Err(ConfigError::Validation(format!(
                "[executor.models].{key}: лишний агент"
            )));
        }
        // uwuwu#1726: имена агентов выводим из доменного Agent через
        // канонический agent_name — строковый дрейф теперь ловится компилятором.
        for agent in [
            uwuwu_domain::Agent::Developer,
            uwuwu_domain::Agent::PlanReviewer,
            uwuwu_domain::Agent::CodeQualityReviewer,
            uwuwu_domain::Agent::Tester,
            uwuwu_domain::Agent::TestReviewer,
            uwuwu_domain::Agent::Analyst,
            uwuwu_domain::Agent::AnalystReviewer,
            uwuwu_domain::Agent::Dreamer,
        ] {
            let name = uwuwu_usecase::agent_name(agent);
            if !models.contains_key(name) {
                return Err(ConfigError::Validation(format!(
                    "[executor.models].{name}: нет назначения"
                )));
            }
        }
        // "default" — базовый слот, не вариант Agent.
        if !models.contains_key("default") {
            return Err(ConfigError::Validation(
                "[executor.models].default: нет назначения".into(),
            ));
        }
        Ok(())
    }

    /// Старт-проверки секции [pipeline] (uwuwu#1798).
    fn validate_pipeline(&self) -> Result<(), ConfigError> {
        let p = &self.pipeline;
        for (name, ok) in [
            ("review_round_cap", p.review_round_cap > 0),
            ("slot_session_live_ms", p.slot_session_live_ms > 0),
            ("clean_journal_cap", p.clean_journal_cap > 0),
            ("spawn_cooldown_ms", p.spawn_cooldown_ms > 0),
            ("stall_silence_ms", p.stall_silence_ms > 0),
            ("stall_ping_every_ms", p.stall_ping_every_ms > 0),
            ("stall_max_pings", p.stall_max_pings > 0),
            ("stall_soft_silence_ms", p.stall_soft_silence_ms > 0),
            ("stall_soft_every_ms", p.stall_soft_every_ms > 0),
            ("stall_job_horizon_ms", p.stall_job_horizon_ms > 0),
            ("probe_degrade_min_rows", p.probe_degrade_min_rows > 0),
            ("limit_signal_threshold", p.limit_signal_threshold > 0),
            ("limit_signal_cooldown_ms", p.limit_signal_cooldown_ms > 0),
            ("analyst_wave_cooldown_ms", p.analyst_wave_cooldown_ms > 0),
            ("analyst_cycle_limit", p.analyst_cycle_limit > 0),
            (
                "analyst_review_cooldown_ms",
                p.analyst_review_cooldown_ms > 0,
            ),
            ("dreamer_idle_ms", p.dreamer_idle_ms > 0),
            ("cron_run_silence_ms", p.cron_run_silence_ms > 0),
            ("cron_late_fire_window_ms", p.cron_late_fire_window_ms > 0),
            ("questions_round_cap", p.questions_round_cap > 0),
            ("questions_ttl_ms", p.questions_ttl_ms > 0),
            ("incident_threshold", p.incident_threshold > 0),
            ("incident_window_ms", p.incident_window_ms > 0),
            ("incident_cooldown_ms", p.incident_cooldown_ms > 0),
            ("state_cap", p.state_cap > 0),
            ("spawn_budget_window_ms", p.spawn_budget_window_ms > 0),
            ("memory_snapshot_period_ms", p.memory_snapshot_period_ms > 0),
            ("sidecar_timeout_ms", p.sidecar_timeout_ms > 0),
            ("budget_floor", p.budget_floor > 0),
            ("sweep_batch_cap", p.sweep_batch_cap > 0),
            ("env_gc_batch_cap", p.env_gc_batch_cap > 0),
            (
                "env_gc_verdict_deadline_ms",
                p.env_gc_verdict_deadline_ms > 0,
            ),
            (
                "env_gc_bootstrap_delete_attempts",
                p.env_gc_bootstrap_delete_attempts > 0,
            ),
            ("clean_batch_cap", p.clean_batch_cap > 0),
            ("verify_attempts", p.verify_attempts > 0),
            ("verify_pause_ms", p.verify_pause_ms > 0),
            (
                "session_lost_escalate_after",
                p.session_lost_escalate_after > 0,
            ),
            (
                "task_env_command_budget_ms",
                p.task_env_command_budget_ms > 0,
            ),
            (
                "executor_unavailable_threshold",
                p.executor_unavailable_threshold > 0,
            ),
            (
                "executor_unavailable_window_ms",
                p.executor_unavailable_window_ms > 0,
            ),
            (
                "executor_unavailable_cooldown_ms",
                p.executor_unavailable_cooldown_ms > 0,
            ),
        ] {
            if !ok {
                return Err(ConfigError::Validation(format!(
                    "[pipeline] {name} должен быть > 0"
                )));
            }
        }
        for (name, empty) in [
            ("cron_dir", p.cron_dir.trim().is_empty()),
            ("task_env_gc_script", p.task_env_gc_script.trim().is_empty()),
            ("peak_provider", p.peak_provider.trim().is_empty()),
        ] {
            if empty {
                return Err(ConfigError::Validation(format!(
                    "[pipeline] {name} не может быть пустым"
                )));
            }
        }
        Ok(())
    }

    /// Старт-проверки секции [db] (uwuwu#2216).
    fn validate_db(&self) -> Result<(), ConfigError> {
        let d = &self.db;
        for (name, ok) in [
            ("pool_size", d.pool_size > 0),
            ("connect_timeout_secs", d.connect_timeout_secs > 0),
            ("statement_timeout_ms", d.statement_timeout_ms > 0),
            ("lock_timeout_secs", d.lock_timeout_secs > 0),
        ] {
            if !ok {
                return Err(ConfigError::Validation(format!(
                    "[db] {name} должен быть > 0"
                )));
            }
        }
        Ok(())
    }

    /// Старт-проверки секции [search] (uwuwu#1798).
    fn validate_search(&self) -> Result<(), ConfigError> {
        let s = &self.search;
        for (name, ok) in [
            ("semantic_sync_budget", s.semantic_sync_budget > 0),
            ("embed_dims", s.embed_dims > 0),
            ("embed_batch", s.embed_batch > 0),
            ("connect_secs", s.connect_secs > 0),
            ("query_total_secs", s.query_total_secs > 0),
            ("batch_total_secs", s.batch_total_secs > 0),
            ("chunk_chars", s.chunk_chars > 0),
            ("digest_chars", s.digest_chars > 0),
            ("recent_issues_cap", s.recent_issues_cap > 0),
            ("query_overfetch_factor", s.query_overfetch_factor > 0),
            ("sync_backoff_ms", s.sync_backoff_ms > 0),
        ] {
            if !ok {
                return Err(ConfigError::Validation(format!(
                    "[search] {name} должен быть > 0"
                )));
            }
        }
        if s.embed_model.trim().is_empty() {
            return Err(ConfigError::Validation(
                "[search] embed_model не может быть пустым".into(),
            ));
        }
        Ok(())
    }

    /// Старт-проверки секции [api] (uwuwu#1798).
    fn validate_api(&self) -> Result<(), ConfigError> {
        let a = &self.api;
        if a.person_slug.trim().is_empty() {
            return Err(ConfigError::Validation(
                "[api] person_slug не может быть пустым".into(),
            ));
        }
        if a.default_project.trim().is_empty() {
            return Err(ConfigError::Validation(
                "[api] default_project не может быть пустым".into(),
            ));
        }
        for (name, ok) in [
            ("card_comments", a.card_comments > 0),
            ("section_guard_floor", a.section_guard_floor > 0),
            ("title_max_chars", a.title_max_chars > 0),
            ("goal_gist_glyphs", a.goal_gist_glyphs > 0),
            ("post_retention_days", a.post_retention_days > 0),
        ] {
            if !ok {
                return Err(ConfigError::Validation(format!(
                    "[api] {name} должен быть > 0"
                )));
            }
        }
        Ok(())
    }

    /// Старт-проверки секции [github] (uwuwu#1798).
    fn validate_github(&self) -> Result<(), ConfigError> {
        let g = &self.github;
        if g.page_size > 100 {
            return Err(ConfigError::Validation(
                "[github] page_size > 100: GraphQL GitHub принимает first в 1..100".into(),
            ));
        }
        if g.rest_per_page > 100 {
            return Err(ConfigError::Validation(
                "[github] rest_per_page > 100: GitHub молча обрежет per_page до 100".into(),
            ));
        }
        for (name, ok) in [
            ("http_timeout_secs", g.http_timeout_secs > 0),
            ("gql_budget_low", g.gql_budget_low > 0),
            ("page_size", g.page_size > 0),
            ("max_pages", g.max_pages > 0),
            ("verify_gql_attempts", g.verify_gql_attempts > 0),
            ("verify_gql_pause_ms", g.verify_gql_pause_ms > 0),
            ("transport_retry_pause_ms", g.transport_retry_pause_ms > 0),
            ("transport_retry_attempts", g.transport_retry_attempts > 0),
            ("item_pages", g.item_pages > 0),
            ("items_ttl_secs", g.items_ttl_secs > 0),
            ("meta_ttl_secs", g.meta_ttl_secs > 0),
            ("status_ttl_secs", g.status_ttl_secs > 0),
            ("snap_cache_ttl_secs", g.snap_cache_ttl_secs > 0),
            ("status_cache_ttl_secs", g.status_cache_ttl_secs > 0),
            ("gql_backoff_secs", g.gql_backoff_secs > 0),
            ("rest_per_page", g.rest_per_page > 0),
            ("docs_grep_timeout_secs", g.docs_grep_timeout_secs > 0),
            ("docs_grep_deadline_secs", g.docs_grep_deadline_secs > 0),
            ("docs_grep_docs_cap", g.docs_grep_docs_cap > 0),
            ("docs_grep_text_cap_bytes", g.docs_grep_text_cap_bytes > 0),
        ] {
            if !ok {
                return Err(ConfigError::Validation(format!(
                    "[github] {name} должен быть > 0"
                )));
            }
        }
        if g.status_ttl_secs < g.items_ttl_secs {
            return Err(ConfigError::Validation(
                "[github] status_ttl_secs < items_ttl_secs: инвариант #1346".into(),
            ));
        }
        Ok(())
    }

    /// Старт-проверки секции [bots] (uwuwu#1798).
    fn validate_bots(&self) -> Result<(), ConfigError> {
        let bots = &self.bots;
        for (name, ok) in [
            ("tg_poll_sec", bots.tg_poll_sec > 0),
            ("retry_pause_ms", bots.retry_pause_ms > 0),
            ("guard_backoff_base_ms", bots.guard_backoff_base_ms > 0),
            ("guard_backoff_cap_ms", bots.guard_backoff_cap_ms > 0),
            ("guard_healthy_ms", bots.guard_healthy_ms > 0),
            ("reply_cap_ms", bots.reply_cap_ms > 0),
            ("reply_poll_ms", bots.reply_poll_ms > 0),
            ("bot_debounce_ms", bots.bot_debounce_ms > 0),
            ("chunk_reply_chars", bots.chunk_reply_chars > 0),
        ] {
            if !ok {
                return Err(ConfigError::Validation(format!(
                    "[bots] {name} должен быть > 0"
                )));
            }
        }
        Ok(())
    }

    /// Старт-проверки секции [notify] (#2318 S1): включённая секция с
    /// нулевым таймаутом ТГ-клиента — опечатка, а не «без таймаута».
    fn validate_notify(&self) -> Result<(), ConfigError> {
        if let Some(n) = &self.notify {
            if n.tg_http_timeout_secs == 0 {
                return Err(ConfigError::Validation(
                    "[notify] tg_http_timeout_secs должен быть > 0".into(),
                ));
            }
        }
        Ok(())
    }

    /// Старт-проверки секции [blob] (uwuwu#1798).
    fn validate_blob(&self) -> Result<(), ConfigError> {
        let b = &self.blob;
        if b.presign_ttl_secs > 7 * 24 * 60 * 60 {
            return Err(ConfigError::Validation(
                "[blob] presign_ttl_secs > 7 суток: подпись SigV4 не живёт дольше".into(),
            ));
        }
        for (name, ok) in [
            ("presign_put_ttl_secs", b.presign_put_ttl_secs > 0),
            ("presign_ttl_secs", b.presign_ttl_secs > 0),
            ("max_bytes", b.max_bytes > 0),
            ("put_sign_ttl_secs", b.put_sign_ttl_secs > 0),
            ("asset_name_max_bytes", b.asset_name_max_bytes > 0),
        ] {
            if !ok {
                return Err(ConfigError::Validation(format!(
                    "[blob] {name} должен быть > 0"
                )));
            }
        }
        Ok(())
    }

    fn validate(&self) -> Result<(), ConfigError> {
        if self.poll_sec < 10 || self.poll_sec > 3600 {
            return Err(ConfigError::Validation("poll_sec вне 10..=3600".into()));
        }
        if self.project.is_empty() {
            return Err(ConfigError::Validation("нет ни одного [[project]]".into()));
        }
        if self.policy.cup == 0 {
            return Err(ConfigError::Validation("cup = 0 (конвейер стоит)".into()));
        }
        // [quota] (#1477): пустой base_url — включённая секция, которая
        // молча не работает (Err пробы на каждый гейт) — громче на старте
        if let Some(q) = &self.quota {
            if q.base_url.trim().is_empty() {
                return Err(ConfigError::Validation("[quota] base_url пуст".into()));
            }
            if q.provider.trim().is_empty() {
                return Err(ConfigError::Validation(
                    "[quota] provider пуст (#2271 срез F): гейт не знает, \
                     к какому провайдеру применять лимитную паузу"
                        .into(),
                ));
            }
        }
        self.validate_oauth()?;
        // env-gc (#1431): снос обязан успевать до архивации строки в
        // холодный ящик — иначе env уходит в сироты вне досягаемости
        // доски. sweep_days = 0 (клин выключен) — инвариант не применим.
        if self.env_gc_hours > 0
            && self.sweep_days > 0
            && u64::from(self.env_gc_hours) >= u64::from(self.sweep_days) * 24
        {
            return Err(ConfigError::Validation(format!(
                "env_gc_hours ({}) обязан быть меньше sweep_days ({}) × 24: снос env должен успеть до архивации строки",
                self.env_gc_hours, self.sweep_days
            )));
        }
        if !self.executor.url.starts_with("http") {
            return Err(ConfigError::Validation("executor.url не http(s)".into()));
        }
        // [compact] (#1221, ревью L4): нулевые пороги легальны (стенды),
        // но nan/минус — конфиг-опечатка, меняющая семантику на «стрелять
        // при каждом проходе» — громкий старт вместо тихой миссемантики.
        if let Some(c) = &self.compact {
            if !c.min_context_pct.is_finite() || c.min_context_pct < 0.0 {
                return Err(ConfigError::Validation(
                    "compact.min_context_pct обязан быть конечным и ≥ 0".into(),
                ));
            }
        }
        self.validate_executors()?;
        // [secrets] (#1892): включённая секция с нулевым кэшем — опечатка
        // конфига; громкий старт вместо тихого «кэш 0» у redb.
        if let Some(s) = &self.secrets {
            if s.cache_size_bytes == 0 {
                return Err(ConfigError::Validation(
                    "[secrets] cache_size_bytes обязан быть > 0".into(),
                ));
            }
        }
        for p in &self.project {
            if p.name.is_empty() {
                return Err(ConfigError::Validation(
                    "проект без имени: {name,board,repo}".into(),
                ));
            }
            // #1892 NFT-5: запись-«владелец бакета» (board/repo/checkout/
            // env_root все пусты) легальна; смешанный набор — отказ старта:
            // полупроект конвейера не должен тихо терять спавны.
            let fields = [&p.board, &p.repo, &p.checkout, &p.env_root];
            let present = fields
                .iter()
                .filter(|f| f.as_deref().is_some_and(|v| !v.trim().is_empty()))
                .count();
            if present != 0 && present != 4 {
                return Err(ConfigError::Validation(format!(
                    "проект «{}»: поля {{board,repo,checkout,env_root}} либо все заданы, либо все пусты (запись-владелец бакета, #1892)",
                    p.name
                )));
            }
            if let Some(target) = p.executor.as_deref().map(str::trim) {
                let known =
                    target == self.executor.name || self.executors.iter().any(|e| e.name == target);
                if !known {
                    return Err(ConfigError::Validation(format!(
                        "проект «{}»: executor «{}» не найден ([executor] или [[executors]])",
                        p.name, target
                    )));
                }
            }
        }
        Ok(())
    }

    /// [oauth] (#1814): issuer — https (http только loopback для
    /// стенда), resource — абсолютный URL того же origin без фрагмента,
    /// скоупы — подмножество фиксированного списка, лимиты/TTL > 0.
    fn validate_oauth(&self) -> Result<(), ConfigError> {
        let Some(o) = &self.oauth else {
            return Ok(());
        };
        Self::validate_oauth_cfg(o)
    }

    /// Шов ради юнит-тестов (#1814): ассоциированная функция без self.
    pub(crate) fn validate_oauth_cfg(o: &OauthCfg) -> Result<(), ConfigError> {
        let issuer_https = o.issuer.strip_prefix("https://");
        let issuer_loopback = uri_host(&o.issuer)
            .filter(|_| o.issuer.starts_with("http://"))
            .filter(|host| is_loopback_host(host));
        if issuer_https.is_none() && issuer_loopback.is_none() {
            return Err(ConfigError::Validation(
                "[oauth] issuer обязан быть https (http — только loopback для стенда)".into(),
            ));
        }
        let origin_of = |url: &str| {
            let rest = url
                .strip_prefix("https://")
                .or_else(|| url.strip_prefix("http://"))?;
            let host_port = rest.split('/').next()?;
            if host_port.is_empty() || url.contains('#') {
                return None;
            }
            let scheme = if url.starts_with("https://") {
                "https"
            } else {
                "http"
            };
            Some(format!("{scheme}://{host_port}"))
        };
        let (Some(issuer_origin), Some(resource_origin)) =
            (origin_of(&o.issuer), origin_of(&o.resource))
        else {
            return Err(ConfigError::Validation(
                "[oauth] issuer/resource обязаны быть абсолютными URL без фрагмента".into(),
            ));
        };
        if issuer_origin != resource_origin {
            return Err(ConfigError::Validation(
                "[oauth] resource обязан быть того же origin, что issuer".into(),
            ));
        }
        if o.scopes.is_empty() || o.scopes.iter().any(|s| !OAUTH_SCOPES.contains(&s.as_str())) {
            return Err(ConfigError::Validation(format!(
                "[oauth] scopes — подмножество фиксированного списка {OAUTH_SCOPES:?}"
            )));
        }
        // Ненулевые лимиты и окна: ноль — «выключенный» лимитер, а не
        // строгий; тихая смена семантики хуже громкого старта.
        for (name, v) in [
            ("register_limit", u64::from(o.register_limit)),
            ("register_window_min", o.register_window_min),
            ("login_limit", u64::from(o.login_limit)),
            ("login_window_min", o.login_window_min),
            ("client_ttl_days", o.client_ttl_days),
        ] {
            if v == 0 {
                return Err(ConfigError::Validation(format!(
                    "[oauth] {name} обязан быть > 0"
                )));
            }
        }
        Ok(())
    }

    /// Именованные исполнители (#1203): имена уникальны и не равны
    /// дефолтному, url http(s) — битый конфиг громко падает на старте.
    fn validate_executors(&self) -> Result<(), ConfigError> {
        let mut names = std::collections::BTreeSet::new();
        for e in &self.executors {
            if e.name.trim().is_empty() {
                return Err(ConfigError::Validation("executors[].name пуст".into()));
            }
            if !e.url.starts_with("http") {
                return Err(ConfigError::Validation(format!(
                    "executor «{}»: url не http(s)",
                    e.name
                )));
            }
            if e.name == self.executor.name {
                return Err(ConfigError::Validation(format!(
                    "executor «{}» дублирует имя дефолтного [executor]",
                    e.name
                )));
            }
            if !names.insert(e.name.as_str()) {
                return Err(ConfigError::Validation(format!(
                    "executor «{}» уже в конфиге",
                    e.name
                )));
            }
        }
        Ok(())
    }

    /// Секреты: observe обходится без пароля опенкода (спавнов нет).
    pub fn secrets(&self) -> Result<Secrets, ConfigError> {
        let gh_token = non_empty_env(ENV_GH_TOKEN).ok_or_else(|| {
            ConfigError::Validation(format!("{ENV_GH_TOKEN} обязателен (доступ к hub)"))
        })?;
        let bearer = non_empty_env(ENV_BEARER).ok_or_else(|| {
            ConfigError::Validation(format!("{ENV_BEARER} обязателен (HTTP/MCP гейт)"))
        })?;
        let opencode_password = non_empty_env(ENV_OPENCODE_PASSWORD);
        let opencode_gate_cookie = non_empty_env(ENV_OPENCODE_GATE);
        let gitea_tokens = match non_empty_env(ENV_GITEA_TOKENS) {
            Some(raw) => parse_gitea_tokens(&raw)?,
            None => HashMap::new(),
        };
        if self.mode() == ModeCfg::Live && opencode_password.is_none() {
            return Err(ConfigError::Validation(format!(
                "{ENV_OPENCODE_PASSWORD} обязателен в live-режиме (спавны)"
            )));
        }
        // [oauth] (#1814): секция без пароля — громкий старт, как
        // [notify]/[quota]; секция отсутствует — None, OAuth выключен.
        let oauth_login_password = match &self.oauth {
            None => None,
            Some(o) => Some(non_empty_env(&o.password_env).ok_or_else(|| {
                ConfigError::Validation(format!(
                    "{} обязателен (секция [oauth] включена, вход владельца)",
                    o.password_env
                ))
            })?),
        };
        // PostgreSQL вики (uwuwu#2216): вне memory-стенда DATABASE_URL
        // обязателен — тихого ухода на GitHub-вики больше нет.
        let database_url = if self.hub.driver == "memory" {
            non_empty_env(ENV_DATABASE_URL).unwrap_or_default()
        } else {
            non_empty_env(ENV_DATABASE_URL).ok_or_else(|| {
                ConfigError::Validation(format!(
                    "{ENV_DATABASE_URL} обязателен (PostgreSQL вики и поиска, uwuwu#2216)"
                ))
            })?
        };
        Ok(Secrets {
            gh_token,
            opencode_password,
            opencode_gate_cookie,
            gitea_tokens,
            bearer,
            oauth_login_password,
            database_url,
        })
    }

    /// ТГ-сигнализация инцидентов конвейера: сталл-детект (#1281),
    /// деградация executor'а (#1312). Секция не задана — off; задана,
    /// а env пуст — честная ошибка старта (канон секретов).
    pub fn tg_notify(&self) -> Result<Option<(String, i64)>, ConfigError> {
        match &self.notify {
            None => Ok(None),
            Some(n) => match non_empty_env(&n.tg_token_env) {
                Some(token) => Ok(Some((token, n.tg_chat_id))),
                None => Err(ConfigError::Validation(format!(
                    "{} обязателен (инцидент-сигнализация ТГ)",
                    n.tg_token_env
                ))),
            },
        }
    }

    /// Путь state-файла: env > рядом с конфигом.
    pub fn state_path(&self, config_path: &std::path::Path) -> PathBuf {
        std::env::var(ENV_STATE_PATH)
            .map(PathBuf::from)
            .unwrap_or_else(|_| config_path.with_file_name("state.json"))
    }

    /// Порт конфига → план тика юзкейса. Валидация конфига — здесь
    /// (деплой-данные): непустые имя/доска/чекауты, repo owner/name,
    /// дубли имён; битый конфиг — громкая ошибка старта.
    pub fn to_tick_plan(&self) -> Result<TickPlan, String> {
        let mut names = std::collections::BTreeSet::new();
        for p in &self.project {
            let name = p.name.trim();
            if name.is_empty() {
                return Err("проект без имени".into());
            }
            if !names.insert(name.to_string()) {
                return Err(format!("проект «{name}» уже в конфиге"));
            }
            // #1892 NFT-5: запись-владелец бакета (все четыре поля пусты)
            // в план тика не попадает — доски и спавнов у неё нет.
            let full = [&p.board, &p.repo, &p.checkout, &p.env_root]
                .iter()
                .all(|f| f.as_deref().is_some_and(|v| !v.trim().is_empty()));
            if !full {
                continue;
            }
            let repo = p.repo.as_deref().unwrap_or_default().trim();
            if repo.split('/').count() != 2 {
                return Err(format!(
                    "проект «{name}»: repo «{repo}» не в форме owner/name"
                ));
            }
        }
        Ok(TickPlan {
            mode: match self.mode() {
                ModeCfg::Observe => Mode::Observe,
                ModeCfg::Live => Mode::Live,
            },
            policy: SpawnPolicy {
                cup: self.policy.cup,
                peak: PeakWindow {
                    enabled: self.policy.peak.enabled,
                    start_min: self.policy.peak.start_min,
                    end_min: self.policy.peak.end_min,
                },
            },
            boards: self
                .project
                .iter()
                .filter_map(|p| {
                    // Записи-владельцы бакетов (#1892) в план тика не попадают.
                    let full = [&p.board, &p.repo, &p.checkout, &p.env_root]
                        .iter()
                        .all(|f| f.as_deref().is_some_and(|v| !v.trim().is_empty()));
                    full.then(|| BoardPlan {
                        project: p.name.trim().to_string(),
                        board: p.board.as_deref().unwrap_or_default().trim().to_string(),
                        repo: p.repo.as_deref().unwrap_or_default().trim().to_string(),
                        checkout: p.checkout.as_deref().unwrap_or_default().trim().to_string(),
                        env_root: p.env_root.as_deref().unwrap_or_default().trim().to_string(),
                    })
                })
                .collect(),
        })
    }
}

pub(crate) fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.is_empty())
}

/// Хост URL для allowlist-проверок (#1814): схема и путь отрезаются,
/// userinfo — часть после последнего `@`, порт отрезается (IPv6 —
/// в скобках), регистр гасится. `None` — не абсолютный URI.
pub(crate) fn uri_host(url: &str) -> Option<String> {
    let rest = url.split_once("://").map(|(_, r)| r)?;
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() || url.contains('#') {
        return None;
    }
    let host_port = authority.rsplit('@').next().unwrap_or("");
    if host_port.is_empty() {
        return None;
    }
    let host = if let Some(v6) = host_port.strip_prefix('[') {
        // Скобки обязаны закрывать весь литерал: `[::1]:port` — да,
        // `[::1].evil` — нет (такого хоста не существует).
        let (inside, rest) = v6.split_once(']')?;
        if !rest.is_empty() && !rest.starts_with(':') {
            return None;
        }
        inside
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    if host.is_empty() {
        return None;
    }
    Some(host.to_lowercase())
}

/// Loopback-хосты для стенда (#1814): точное множество, не префикс.
pub(crate) fn is_loopback_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

/// GITEA_TOKENS → мапа host → token: пары через запятую, разделитель `=`
/// (#1269). Битая пара (без `=`, пустой host/token) — громкая ошибка
/// старта: тихий пропуск пары прятал бы неработающий инстанс.
fn parse_gitea_tokens(raw: &str) -> Result<HashMap<String, String>, ConfigError> {
    let mut tokens = HashMap::new();
    for pair in raw.split(',') {
        let pair = pair.trim();
        if pair.is_empty() {
            continue;
        }
        let Some((host, token)) = pair.split_once('=') else {
            return Err(ConfigError::Validation(format!(
                "{ENV_GITEA_TOKENS}: пара без '=' (host=token): {pair:?}"
            )));
        };
        let (host, token) = (host.trim(), token.trim());
        if host.is_empty() || token.is_empty() {
            return Err(ConfigError::Validation(format!(
                "{ENV_GITEA_TOKENS}: пустой host или token в паре {pair:?}"
            )));
        }
        if tokens.contains_key(host) {
            return Err(ConfigError::Validation(format!(
                "{ENV_GITEA_TOKENS}: дубликат хоста {host:?} — последний токен молча перезатирал бы предыдущий"
            )));
        }
        tokens.insert(host.to_string(), token.to_string());
    }
    Ok(tokens)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// uwuwu#1798: единый тестовый билдер. Inline-каркас теста не несёт
    /// операционные секции — недостающие берутся из коммитнутого носителя.
    /// Секции, уже присутствующие в каркасе, не перезаписываются.
    fn parse_test_config(src: &str) -> Result<Config, toml::de::Error> {
        let base: toml::Value =
            toml::from_str(&committed_config()).expect("committed config валиден");
        let mut value: toml::Value = toml::from_str(src)?;
        let table = value.as_table_mut().expect("корень TOML — таблица");
        if let Some(executor) = table
            .get_mut("executor")
            .and_then(toml::Value::as_table_mut)
        {
            if let Some(base_executor) = base.get("executor") {
                for key in ["model_aliases", "models"] {
                    if !executor.contains_key(key) {
                        if let Some(v) = base_executor.get(key) {
                            executor.insert(key.to_string(), v.clone());
                        }
                    }
                }
            }
        }
        for section in ["search", "pipeline", "api", "github", "blob", "bots", "db"] {
            if !table.contains_key(section) {
                if let Some(v) = base.get(section) {
                    table.insert(section.to_string(), v.clone());
                }
            }
        }
        toml::from_str(&toml::to_string(&value).expect("toml сериализуется"))
    }

    fn example() -> &'static str {
        include_str!("../../../config.example.toml")
    }

    #[test]
    fn parses_gitea_tokens_env() {
        // #1269: мапа host=token через запятую; пробелы и пустые пары терпимы
        let tokens =
            parse_gitea_tokens(" git.example.invalid = tok1 , git.saas.example=tok2 ,, ").unwrap();
        assert_eq!(
            tokens.get("git.example.invalid").map(String::as_str),
            Some("tok1")
        );
        assert_eq!(
            tokens.get("git.saas.example").map(String::as_str),
            Some("tok2")
        );
        assert_eq!(parse_gitea_tokens("").unwrap().len(), 0);
        assert!(
            parse_gitea_tokens("host-without-token").is_err(),
            "пара без '=' — громкая ошибка старта"
        );
        assert!(
            parse_gitea_tokens("host=").is_err(),
            "пустой token — громкая ошибка старта"
        );
        assert!(
            parse_gitea_tokens("=tok").is_err(),
            "пустой host — громкая ошибка старта"
        );
        assert!(
            parse_gitea_tokens("git.example.invalid=tok1,git.example.invalid=tok2").is_err(),
            "дубликат хоста — громкая ошибка старта, не молчаливый last-wins"
        );
    }

    /// uwuwu#1726: тест-пин Values example-конфига снят. Проверяем
    /// поведение: шаблон грузится и даёт валидный план, без чисел.
    #[test]
    fn example_config_builds_tick_plan() {
        let cfg = parse_test_config(example()).expect("example валиден");
        let plan = cfg.to_tick_plan().expect("проекты валидны");
        assert!(
            !plan.boards.is_empty(),
            "проекты из конфига доезжают в план"
        );
    }

    #[test]
    fn rejects_empty_projects() {
        let raw = r#"
            mode = "observe"
            [hub]
            repo = "a/b"
            [executor]
            name = "node-a"
            url = "http://127.0.0.1:1"
            [policy]
            cup = 7
            peak = { enabled = false, start_min = 0, end_min = 0 }
        "#;
        let err = parse_test_config(raw).expect_err("должен упасть");
        assert!(err.to_string().contains("project"), "{err}");
    }

    #[test]
    fn broken_project_fails_loudly_in_domain() {
        // repo без owner/ — домен отклоняет при сборке плана (не в рантайме)
        let raw = r#"
            mode = "observe"
            [hub]
            repo = "a/b"
            [executor]
            name = "node-a"
            url = "http://127.0.0.1:1"
            [policy]
            cup = 7
            peak = { enabled = false, start_min = 0, end_min = 0 }
            [[project]]
            name = "p"
            board = "B"
            repo = "просто-имя"
            checkout = "/c"
            env_root = "/e"
        "#;
        let cfg = parse_test_config(raw).expect("toml парсится");
        let err = cfg.to_tick_plan().expect_err("домен отклоняет");
        assert!(err.contains("owner/name"), "{err}");
    }

    fn base_two_projects() -> String {
        r#"
            mode = "observe"
            [hub]
            repo = "a/b"
            [executor]
            name = "node-a"
            url = "http://127.0.0.1:1"
            [policy]
            cup = 7
            peak = { enabled = false, start_min = 0, end_min = 0 }
            [[project]]
            name = "uwuwu"
            board = "B1"
            repo = "o/r"
            checkout = "/c1"
            env_root = "/e"
        "#
        .to_string()
    }

    #[test]
    fn parses_named_executors_and_project_reference() {
        let raw = format!(
            "{}\n[[executors]]\nname = \"node-b\"\nurl = \"http://127.0.0.1:2\"\n\
             [[project]]\nname = \"game-project\"\nboard = \"B2\"\nrepo = \"o/r\"\n\
             checkout = \"D:/game-project\"\nenv_root = \"D:/e\"\nexecutor = \"node-b\"\n",
            base_two_projects()
        );
        let cfg = parse_test_config(&raw).expect("toml парсится");
        assert_eq!(cfg.executors.len(), 1);
        assert_eq!(cfg.executors[0].name, "node-b");
        assert_eq!(
            cfg.project[1].executor.as_deref(),
            Some("node-b"),
            "ссылка проекта на именованный исполнитель"
        );
        cfg.validate().expect("конфиг валиден");
    }

    #[test]
    fn project_without_executor_defaults_silently() {
        let raw = base_two_projects();
        let cfg = parse_test_config(&raw).expect("toml парсится");
        assert!(
            cfg.project[0].executor.is_none(),
            "нет поля — дефолтный исполнитель (обратная совместимость)"
        );
        cfg.validate().expect("конфиг валиден");
    }

    #[test]
    fn rejects_duplicate_executor_names() {
        let raw = format!(
            "{}\n[[executors]]\nname = \"node-b\"\nurl = \"http://127.0.0.1:2\"\n\
             [[executors]]\nname = \"node-b\"\nurl = \"http://127.0.0.1:3\"\n",
            base_two_projects()
        );
        let cfg = parse_test_config(&raw).expect("toml парсится");
        let err = cfg.validate().expect_err("дубль имени должен падать");
        assert!(err.to_string().contains("уже в конфиге"), "{err}");
    }

    #[test]
    fn compact_nan_and_negative_context_pct_fail_loudly() {
        // ревью L4 #1221: nan/минус — конфиг-опечатка, меняющая семантику
        // на «стрелять при каждом проходе»; нулевые пороги легальны
        for pct in ["nan", "-5.0"] {
            let raw = format!(
                "{}\n[compact]\nidle_min = 0\nmin_context_pct = {pct}\ncooldown_min = 1\n",
                base_two_projects()
            );
            let cfg = parse_test_config(&raw).expect("toml парсится");
            let err = cfg.validate().expect_err("битый [compact] должен падать");
            assert!(err.to_string().contains("min_context_pct"), "{err}");
        }
        // легальная секция проходит
        let raw = format!(
            "{}\n[compact]\nidle_min = 0\nmin_context_pct = 0.0\ncooldown_min = 1\n",
            base_two_projects()
        );
        let cfg = parse_test_config(&raw).expect("toml парсится");
        cfg.validate().expect("нулевые пороги легальны");
    }

    #[test]
    fn rejects_executor_named_as_default() {
        let raw = format!(
            "{}\n[[executors]]\nname = \"node-a\"\nurl = \"http://127.0.0.1:2\"\n",
            base_two_projects()
        );
        let cfg = parse_test_config(&raw).expect("toml парсится");
        let err = cfg.validate().expect_err("имя дефолта должно падать");
        assert!(
            err.to_string().contains("дублирует имя дефолтного"),
            "{err}"
        );
    }

    #[test]
    fn rejects_non_http_named_executor_url() {
        let raw = format!(
            "{}\n[[executors]]\nname = \"node-b\"\nurl = \"127.0.0.1:2\"\n",
            base_two_projects()
        );
        let cfg = parse_test_config(&raw).expect("toml парсится");
        let err = cfg.validate().expect_err("не-http url должен падать");
        assert!(err.to_string().contains("не http(s)"), "{err}");
    }

    fn minimal() -> String {
        // минимально валидный конфиг для notify-кейсов (tg_notify не ходит
        // в проекты/исполнителей — каркас только под serde/validate)
        r#"
mode = "observe"
[hub]
repo = "a/b"
[executor]
name = "node-a"
url = "http://127.0.0.1:1"
[policy]
cup = 7
peak = { enabled = false, start_min = 0, end_min = 0 }
[[project]]
name = "p"
board = "B"
repo = "a/c"
checkout = "/tmp/co"
env_root = "/tmp/env"
"#
        .to_string()
    }

    /// Срез 5 #1281: секция [notify] не задана — сигнализация off.
    #[test]
    fn notify_absent_section_is_off() {
        let cfg = parse_test_config(&minimal()).expect("toml парсится");
        let notify = cfg.tg_notify().expect("off-вариант не ошибка старта");
        assert!(notify.is_none(), "нет [notify] — сигнализация off");
    }

    /// Секция задана, а env пуст — честная ошибка старта (канон секретов).
    #[test]
    fn notify_section_without_env_fails_startup() {
        let raw = format!(
            "{}\n[notify]\ntg_token_env = \"UWUWU_TEST_NOTIFY_ABSENT\"\ntg_chat_id = 42\n",
            minimal()
        );
        let cfg = parse_test_config(&raw).expect("toml парсится");
        let err = cfg
            .tg_notify()
            .expect_err("секция без env должна валить старт");
        assert!(
            err.to_string().contains("UWUWU_TEST_NOTIFY_ABSENT"),
            "имя env в тексте ошибки: {err}"
        );
        assert!(err.to_string().contains("конфиг:"), "каноничный префикс");
    }

    /// Шов [oauth] (#1814): секция есть, env пуст — громкая ошибка старта.
    /// Образец — `notify_section_without_env_fails_startup` рядом.
    #[test]
    fn oauth_section_without_env_fails_startup() {
        const KEY: &str = "UWUWU_TEST_OAUTH_ABSENT_1814";
        // secrets() читает и базовые секреты: подкладываем их, чтобы шов
        // [oauth] был первой ошибкой. Глобал процесса — через гварда:
        // восстановление в Drop переживает и падение assert'ов.
        struct EnvGuard {
            key: &'static str,
            old: Option<String>,
        }
        impl EnvGuard {
            fn set(key: &'static str, value: &str) -> Self {
                let old = std::env::var(key).ok();
                std::env::set_var(key, value);
                Self { key, old }
            }
            fn remove(key: &'static str) -> Self {
                let old = std::env::var(key).ok();
                std::env::remove_var(key);
                Self { key, old }
            }
        }
        impl Drop for EnvGuard {
            fn drop(&mut self) {
                match self.old.take() {
                    Some(v) => std::env::set_var(self.key, v),
                    None => std::env::remove_var(self.key),
                }
            }
        }
        let _gh = EnvGuard::set(ENV_GH_TOKEN, "test");
        let _bearer = EnvGuard::set(ENV_BEARER, "test");
        let _absent = EnvGuard::remove(KEY);
        let raw = format!(
            "{}\n[oauth]\nissuer = \"https://auth.example\"\nresource = \"https://auth.example/mcp\"\npassword_env = \"{KEY}\"\n",
            minimal()
        );
        let cfg = parse_test_config(&raw).expect("toml парсится");
        let res = cfg.secrets();
        // Гварды сняты в конце скоупа; результат проверяем после восстановления.
        drop(_gh);
        drop(_bearer);
        drop(_absent);
        let err = res.expect_err("секция без env должна валить старт");
        assert!(
            err.to_string().contains(KEY),
            "имя env в тексте ошибки: {err}"
        );
    }

    /// Секция + env — пара (токен, chat) для TelegramClient.
    #[test]
    fn notify_section_with_env_returns_token_and_chat() {
        // env — глобал процесса: ключ уникален тестам модуля, чистим в конце
        const KEY: &str = "UWUWU_TEST_NOTIFY_PRESENT";
        std::env::set_var(KEY, "tok-123");
        let raw = format!(
            "{}\n[notify]\ntg_token_env = \"{KEY}\"\ntg_chat_id = 42\n",
            minimal()
        );
        let cfg = parse_test_config(&raw).expect("toml парсится");
        let notify = cfg.tg_notify().expect("env задан — пара читается");
        assert_eq!(notify, Some(("tok-123".to_string(), 42)));
        std::env::remove_var(KEY);
    }

    /// #1273: TOML-ключ `port` задаёт порт HTTP-сервера. PORT — глобал
    /// процесса, cargo test гоняет тесты параллельно в одном процессе,
    /// поэтому все env-чувствительные фазы port() живут в одном тесте —
    /// единственном читателе/писателе PORT в наборе (изоляция структурная).
    #[test]
    fn config_toml_port_key_reaches_port() {
        // фаза 1 (красная на master): TOML-ключ port доходит до port()
        std::env::remove_var("PORT");
        let raw = format!("port = 18090\n{}", minimal());
        let cfg = parse_test_config(&raw).expect("toml парсится");
        assert_eq!(
            cfg.port(),
            18090,
            "TOML port проигран дефолту — ключ съеден"
        );

        // фаза 2 (регресс-охрана): env PORT старше TOML
        std::env::set_var("PORT", "5555");
        assert_eq!(cfg.port(), 5555);
        std::env::remove_var("PORT"); // до фазы 3: гварду нужен чистый env

        // uwuwu#1726: фаза «пример врёт про порт» снята — проверка Values
        // шаблона заменена бесконтактной загрузкой в защите конфигов.
    }

    #[test]
    fn rejects_unknown_executor_reference() {
        let raw = format!(
            "{}\n[[project]]\nname = \"game-project\"\nboard = \"B2\"\nrepo = \"o/r\"\n\
             checkout = \"D:/game-project\"\nenv_root = \"D:/e\"\nexecutor = \"нет-такого\"\n",
            base_two_projects()
        );
        let cfg = parse_test_config(&raw).expect("toml парсится");
        let err = cfg
            .validate()
            .expect_err("неизвестный executor должен падать");
        assert!(err.to_string().contains("не найден"), "{err}");
    }

    #[test]
    fn env_gc_defaults_are_off_and_observe() {
        // Safe defaults (#1431): kill-switch 0 + observe — деструктивная
        // механика стартует только наблюдением и по явному конфигу
        let cfg = parse_test_config(&minimal()).expect("toml парсится");
        assert_eq!(cfg.env_gc_hours, 0, "дефолт кода — выключен");
        assert!(cfg.env_gc_observe, "дефолт кода — observe");
        cfg.validate().expect("дефолты валидны");
    }

    #[test]
    fn rejects_env_gc_hours_not_older_than_sweep_days() {
        // Инвариант порядка «снос через час ≪ архивация 7 суток» (#1431):
        // env_gc_hours ≥ sweep_days × 24 при живом клине — громкий старт.
        // Голые ключи — строго до base (после [[project]] они легли бы
        // в таблицу проекта)
        let raw = format!(
            "sweep_days = 1\nenv_gc_hours = 24\n{}\n",
            base_two_projects()
        );
        let cfg = parse_test_config(&raw).expect("toml парсится");
        let err = cfg.validate().expect_err("инвариант порядка обязан падать");
        assert!(err.to_string().contains("env_gc_hours"), "{err}");
    }

    #[test]
    fn env_gc_hours_below_sweep_window_is_valid() {
        // Часовой порог укладывается в суточное окно архивации:
        // 23 ч < 1 сут × 24 — старт разрешён.
        let raw = format!(
            "sweep_days = 1\nenv_gc_hours = 23\n{}\n",
            base_two_projects()
        );
        let cfg = parse_test_config(&raw).expect("toml парсится");
        cfg.validate().expect("порог меньше окна архивации");
    }

    #[test]
    fn env_gc_hours_valid_when_sweep_disabled() {
        // sweep_days = 0 (клин выключен): строки не уходят в архив,
        // сирот не бывает — инвариант порядка не применим
        let raw = format!(
            "sweep_days = 0\nenv_gc_hours = 1\n{}\n",
            base_two_projects()
        );
        let cfg = parse_test_config(&raw).expect("toml парсится");
        cfg.validate()
            .expect("клин выключен — инвариант не применим");
    }

    // ——— носители кода конвейера (#1333) ———

    /// Пин активации (#1822, тест-ревью): гейт квоты живёт в коммитнутом
    /// прод-конфиге. Задача родилась из потери активации — секции нет:
    /// проба None, 429 доходит до сталл-детекта как обычная тишина, строки
    /// паркуются; бут при этом молчит (`main.rs`: `None => None`, события
    /// о выключенной пробе нет). Поэтому отсутствие секции краснеет здесь,
    /// а не падением паркингов в проде (канон носителя #1333). Из значений
    /// пинится только `base_url` — единственное поле без собственного
    /// гарда: пустой бракует validate, опечатка `api_key_env` даёт громкий
    /// отказ старта (`quota.rs`), path держит serde-дефолт
    /// (`cfg_section_parses_with_default_path`). Снять секцию — осознанный
    /// откат: этим же PR правятся данный пин и абзац «Проба квоты
    /// подписки» Деплоймента.
    #[test]
    fn committed_config_carries_quota_gate_1822() {
        let cfg = parse_test_config(&committed_config()).expect("прод-конфиг валиден");
        let q = cfg.quota.as_ref().unwrap_or_else(|| {
            panic!(
                "гейт квоты активирован в проде (#1822): секции [quota] нет — \
                 инцидент «429 → сталл → Needs attention» возвращается; снять \
                 секцию — осознанный откат: правьте этот пин и абзац «Проба \
                 квоты подписки» Деплоймента тем же PR"
            )
        });
        assert_eq!(
            q.base_url, "https://api.z.ai",
            "база провайдера кодинг-плана — z.ai (иначе Err пробы деградирует тихо)"
        );
        assert_eq!(
            q.provider, "zai-coding-plan",
            "#2271 срез F: провайдер гейта обязателен в живом конфиге — \
             без него лимитная пауза применялась к чужим моделям (#2244)"
        );
    }

    /// Живой прод-конфиг (server/config.toml коммитится в репо) — контракт
    /// носителей #1333: у не-GitHub проектов `repo` остаётся GitHub-каркасом
    /// (единственный потребитель — PR-слой автомержа prs.probe/merge, код в
    /// форже), `checkout` = мастер-чекаут кода (cwd bootstrap-сессий).
    /// Пин данных Т1: откат checkout проекта с не-GitHub носителем кода на
    /// каркасный путь краснеет здесь, а не падением спавнов на мёртвом cwd.
    #[test]
    fn pipeline_config_carries_code_carrier_contract_1333() {
        let raw = include_str!("../../../config.toml");
        let cfg = parse_test_config(raw).expect("прод-конфиг валиден");
        // uwuwu#1726: проверяем структуру, а не значения конфига.
        for p in &cfg.project {
            // #1892 NFT-5: записи-владельцы бакетов полей конвейера не несут.
            if p.checkout.is_none() {
                continue;
            }
            assert!(
                !p.checkout.as_deref().unwrap_or_default().is_empty(),
                "checkout {} задан",
                p.name
            );
            assert!(
                !p.env_root.as_deref().unwrap_or_default().is_empty(),
                "env_root {} задан",
                p.name
            );
            assert!(
                !p.repo.as_deref().unwrap_or_default().is_empty(),
                "repo {} задан",
                p.name
            );
        }
    }

    /// Живая проба (гвард UWUWU_E2E=1, культура gitea_tests::live_probe_*):
    /// checkout каждого проекта прод-конфига существует и является живым
    /// git-чекаутом с origin — источником base для env-ворктри. Ловит класс
    /// «мёртвого cwd» (#1333: checkout не-GitHub проекта указывал на удалённый
    /// с диска каталог — новые спавны падали на bootstrap-этапе).
    /// Красная демонстрация против доТ1-конфига:
    /// `git show origin/master:server/config.toml > /tmp/cfg.toml &&
    /// UWUWU_E2E=1 UWUWU_CONFIG_UNDER_TEST=/tmp/cfg.toml cargo test -p
    /// uwuwu-server live_probe_config_checkouts`
    #[test]
    fn live_probe_config_checkouts_are_alive_git_worktrees() {
        if std::env::var("UWUWU_E2E").as_deref() != Ok("1") {
            return;
        }
        let default_path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config.toml");
        let path = std::env::var("UWUWU_CONFIG_UNDER_TEST")
            .map(std::path::PathBuf::from)
            .unwrap_or(default_path);
        let raw = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("конфиг читается ({}): {e}", path.display()));
        let cfg = parse_test_config(&raw).expect("конфиг парсится");
        assert!(!cfg.project.is_empty(), "в конфиге есть проекты");
        // Проба живёт на ноде дефолтного экзекьютора: проекты, привязанные к
        // именованному экзекьютору за релеем (checkout — путь той ноды),
        // с этой машины непроверяемы — скип.
        let default_name = cfg.executor.name.as_str();
        let local = cfg
            .project
            .iter()
            .filter(|p| p.executor.as_deref().is_none_or(|e| e == default_name))
            .filter(|p| p.checkout.is_some());
        for p in local {
            let checkout = p.checkout.as_deref().unwrap_or_default();
            let meta = std::fs::metadata(checkout).unwrap_or_else(|e| {
                panic!(
                    "checkout {} существует ({}): {e} — спавны проекта мертвы на cwd",
                    p.name, checkout
                )
            });
            assert!(meta.is_dir(), "checkout {} — каталог", p.name);
            let head = std::process::Command::new("git")
                .args(["-C", checkout, "rev-parse", "--verify", "HEAD"])
                .output()
                .expect("git вызывается");
            assert!(
                head.status.success(),
                "checkout {} — живой git-чекаут (HEAD резолвится): {}",
                p.name,
                String::from_utf8_lossy(&head.stderr)
            );
            let origin = std::process::Command::new("git")
                .args(["-C", checkout, "remote", "get-url", "origin"])
                .output()
                .expect("git вызывается");
            assert!(
                origin.status.success(),
                "checkout {} несёт origin (base для env-ворктри): {}",
                p.name,
                String::from_utf8_lossy(&origin.stderr)
            );
        }
    }

    /// [quota] (#1477, ревью раунд 3 L5): validate видит секцию — пустой
    /// base_url это громкий отказ старта, а не молчаливо неработающая
    /// включённая секция (Err пробы на каждый гейт).
    #[test]
    fn quota_validate_rejects_empty_base_url() {
        let good = format!(
            "{}\n[quota]\nbase_url = \"https://api.z.ai\"\npath = \"/api/monitor/usage/quota/limit\"\napi_key_env = \"UWUWU_ZAI_API_KEY\"\nprovider = \"zai-coding-plan\"\n",
            example()
        );
        let cfg = parse_test_config(&good).expect("toml парсится");
        cfg.validate().expect("непустой base_url валиден");

        let bad = format!(
            "{}\n[quota]\nbase_url = \"\"\npath = \"/api/monitor/usage/quota/limit\"\napi_key_env = \"UWUWU_ZAI_API_KEY\"\nprovider = \"zai-coding-plan\"\n",
            example()
        );
        let cfg = parse_test_config(&bad).expect("toml парсится");
        let err = cfg.validate().expect_err("пустой base_url должен падать");
        assert!(
            err.to_string().contains("base_url"),
            "validate называет причину: {err}"
        );
    }

    /// Коммитнутый носитель — один источник для всех тестов загрузки.
    pub(crate) fn committed_config() -> String {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        std::fs::read_to_string(root.join("config.toml")).expect("config.toml")
    }

    /// Загрузка из произвольного текста тем же путём, что и старт сервера.
    /// Временный каталог убирается до возврата результата, при любом исходе.
    pub(crate) fn load_text(src: &str) -> Result<Config, ConfigError> {
        static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "uwu-cfg-text-test-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("tempdir");
        let path = dir.join("config.toml");
        std::fs::write(&path, src).expect("config");
        let result = Config::load(&path);
        std::fs::remove_dir_all(&dir).ok();
        result
    }

    /// Одна правка в загруженном носителе, загрузка через `Config::load` —
    /// тот же путь, что и на старте сервера (uwuwu#1726).
    fn load_with_override(
        key: &str,
        section: &str,
        value: toml::Value,
    ) -> Result<Config, ConfigError> {
        let mut table: toml::Value = toml::from_str(&committed_config()).expect("toml валиден");
        let entry = table
            .get_mut(section)
            .and_then(|v| v.as_table_mut())
            .unwrap_or_else(|| panic!("[{section}] в базовом конфиге"));
        entry.insert(key.to_string(), value);
        load_text(&toml::to_string(&table).expect("toml сериализуется"))
    }

    /// uwuwu#1798: лишний ключ секции или карты — отказ старта с именем
    /// ключа (deny_unknown_fields), тихого дефолта нет.
    #[test]
    fn extra_keys_in_sections_and_model_maps_are_named_on_load() {
        let base = committed_config();
        for section in ["search", "pipeline", "api", "github", "blob", "bots"] {
            let mut table: toml::Value = toml::from_str(&base).expect("toml валиден");
            table[section]
                .as_table_mut()
                .expect("секция")
                .insert("uwuwu_probe_extra_key".into(), toml::Value::Integer(1));
            let err = load_text(&toml::to_string(&table).expect("toml"))
                .expect_err("лишний ключ секции отклоняет загрузку");
            assert!(
                err.to_string().contains("uwuwu_probe_extra_key"),
                "[{section}]: {err}"
            );
        }
        for map in ["models", "model_aliases"] {
            let mut table: toml::Value = toml::from_str(&base).expect("toml валиден");
            table["executor"][map]
                .as_table_mut()
                .expect("карта")
                .insert(
                    "uwuwu_probe_extra_key".into(),
                    toml::Value::String("flash".into()),
                );
            let err = load_text(&toml::to_string(&table).expect("toml"))
                .expect_err("лишний ключ карты отклоняет загрузку");
            assert!(
                err.to_string().contains("uwuwu_probe_extra_key"),
                "[executor.{map}]: {err}"
            );
        }
    }

    /// Нуль в spawns_max_per_hour — легальный kill-switch, не старт-отказ.
    #[test]
    fn zero_spawns_max_per_hour_is_a_legal_kill_switch() {
        let cfg = load_with_override("spawns_max_per_hour", "pipeline", toml::Value::Integer(0))
            .expect("kill-switch грузится");
        assert_eq!(cfg.pipeline.spawns_max_per_hour, 0);
    }

    /// uwuwu#1726: старт-проверка обязана называть ключ и секцию.
    #[test]
    fn zero_runtime_keys_are_rejected_on_load_with_key_and_section() {
        for (key, section) in [
            ("budget_floor", "pipeline"),
            ("questions_round_cap", "pipeline"),
            ("questions_ttl_ms", "pipeline"),
            ("env_gc_verdict_deadline_ms", "pipeline"),
            ("env_gc_bootstrap_delete_attempts", "pipeline"),
            ("presign_put_ttl_secs", "blob"),
            ("env_gc_batch_cap", "pipeline"),
            ("max_bytes", "blob"),
            ("put_sign_ttl_secs", "blob"),
            ("sweep_batch_cap", "pipeline"),
            ("verify_pause_ms", "pipeline"),
            ("analyst_cycle_limit", "pipeline"),
            ("analyst_review_cooldown_ms", "pipeline"),
            ("analyst_wave_cooldown_ms", "pipeline"),
            ("asset_name_max_bytes", "blob"),
            ("batch_total_secs", "search"),
            ("bot_debounce_ms", "bots"),
            ("card_comments", "api"),
            ("chunk_chars", "search"),
            ("chunk_reply_chars", "bots"),
            ("clean_batch_cap", "pipeline"),
            ("clean_journal_cap", "pipeline"),
            ("connect_secs", "search"),
            ("pool_size", "db"),
            ("connect_timeout_secs", "db"),
            ("statement_timeout_ms", "db"),
            ("lock_timeout_secs", "db"),
            ("cron_late_fire_window_ms", "pipeline"),
            ("cron_run_silence_ms", "pipeline"),
            ("digest_chars", "search"),
            ("dreamer_idle_ms", "pipeline"),
            ("embed_batch", "search"),
            ("embed_dims", "search"),
            ("executor_unavailable_cooldown_ms", "pipeline"),
            ("executor_unavailable_threshold", "pipeline"),
            ("executor_unavailable_window_ms", "pipeline"),
            ("gate_http_timeout_secs", "executor"),
            ("goal_gist_glyphs", "api"),
            ("gql_backoff_secs", "github"),
            ("gql_budget_low", "github"),
            ("guard_backoff_base_ms", "bots"),
            ("guard_backoff_cap_ms", "bots"),
            ("guard_healthy_ms", "bots"),
            ("http_timeout_secs", "github"),
            ("incident_cooldown_ms", "pipeline"),
            ("incident_threshold", "pipeline"),
            ("incident_window_ms", "pipeline"),
            ("item_pages", "github"),
            ("items_ttl_secs", "github"),
            ("limit_signal_cooldown_ms", "pipeline"),
            ("limit_signal_threshold", "pipeline"),
            ("list_limit", "executor"),
            ("max_pages", "github"),
            ("memory_snapshot_period_ms", "pipeline"),
            ("meta_ttl_secs", "github"),
            ("page_size", "github"),
            ("poll_limit", "executor"),
            ("post_retention_days", "api"),
            ("probe_degrade_min_rows", "pipeline"),
            ("query_overfetch_factor", "search"),
            ("query_total_secs", "search"),
            ("recent_issues_cap", "search"),
            ("reply_cap_ms", "bots"),
            ("reply_poll_ms", "bots"),
            ("rest_per_page", "github"),
            ("retry_pause_ms", "bots"),
            ("review_round_cap", "pipeline"),
            ("section_guard_floor", "api"),
            ("semantic_sync_budget", "search"),
            ("session_lost_escalate_after", "pipeline"),
            ("session_max_pages", "executor"),
            ("session_page_limit", "executor"),
            ("sidecar_timeout_ms", "pipeline"),
            ("slot_session_live_ms", "pipeline"),
            ("snap_cache_ttl_secs", "github"),
            ("spawn_budget_window_ms", "pipeline"),
            ("spawn_cooldown_ms", "pipeline"),
            ("stale_update_ms", "executor"),
            ("stall_job_horizon_ms", "pipeline"),
            ("stall_max_pings", "pipeline"),
            ("stall_ping_every_ms", "pipeline"),
            ("stall_silence_ms", "pipeline"),
            ("stall_soft_every_ms", "pipeline"),
            ("stall_soft_silence_ms", "pipeline"),
            ("state_cap", "pipeline"),
            ("status_cache_ttl_secs", "github"),
            ("status_ttl_secs", "github"),
            ("sync_backoff_ms", "search"),
            ("task_env_command_budget_ms", "pipeline"),
            ("tg_poll_sec", "bots"),
            ("title_max_chars", "api"),
            ("transport_retry_attempts", "github"),
            ("transport_retry_pause_ms", "github"),
            ("user_msg_poll_ms", "executor"),
            ("verify_attempts", "pipeline"),
            ("verify_gql_attempts", "github"),
            ("verify_gql_pause_ms", "github"),
            ("verify_pause_ms", "pipeline"),
        ] {
            let err = load_with_override(key, section, toml::Value::Integer(0))
                .expect_err("нуль ключа отклонён на загрузке");
            assert!(err.to_string().contains(key), "{key}: {err}");
            assert!(err.to_string().contains(section), "{section}: {err}");
        }
    }

    /// #2318 S1: нулевой таймаут ТГ-клиента в [notify] — отказ с именем
    /// ключа (секции [notify] в носителе может не быть — отдельный путь,
    /// не через load_with_override).
    #[test]
    fn zero_tg_http_timeout_in_notify_is_rejected_on_load() {
        let src = format!(
            "{}\n[notify]\ntg_token_env = \"UWUWU_TEST_NOTIFY_ABSENT\"\ntg_chat_id = 42\ntg_http_timeout_secs = 0\n",
            committed_config()
        );
        let err = load_text(&src).expect_err("нуль tg_http_timeout_secs отклонён");
        assert!(err.to_string().contains("tg_http_timeout_secs"), "{err}");
        assert!(err.to_string().contains("notify"), "{err}");
    }

    /// uwuwu#1726: пустой слаг персоны ломает person_show — отказ на загрузке.
    #[test]
    fn empty_person_slug_is_rejected_on_load() {
        let err = load_with_override("person_slug", "api", toml::Value::String(String::new()))
            .expect_err("пустой person_slug отклонён на загрузке");
        assert!(err.to_string().contains("person_slug"), "{err}");
    }

    /// uwuwu#1726: `first` GraphQL GitHub ограничен 1..100 — верхняя
    /// граница обязательна, иначе шлюз не вернёт страницу.
    #[test]
    fn page_size_above_github_limit_is_rejected_on_load() {
        let err = load_with_override("page_size", "github", toml::Value::Integer(101))
            .expect_err("page_size > 100 отклонён на загрузке");
        assert!(err.to_string().contains("page_size"), "{err}");
        assert!(err.to_string().contains("100"), "{err}");
    }

    //-- Тестер uwuwu#1726: сценарии «отсутствие ключа/секции» и «однострочная
    // правка» на том же пути Config::load, что и старт сервера.

    /// Удалить одну секцию целиком (до следующей шапки), не меняя остаток.
    fn without_section(src: &str, section: &str) -> String {
        let header = format!("[{section}]");
        let mut skip = false;
        let mut out = String::new();
        for line in src.lines() {
            let trimmed = line.trim();
            if trimmed == header {
                skip = true;
                continue;
            }
            if skip && trimmed.starts_with('[') && trimmed.ends_with(']') {
                skip = false;
            }
            if !skip {
                out.push_str(line);
                out.push('\n');
            }
        }
        out
    }

    /// Удалить одно назначение внутри секции, не задев тот же ключ в другой.
    fn without_assignment(src: &str, section: &str, key: &str) -> String {
        let header = format!("[{section}]");
        let prefix = format!("{key} = ");
        let mut in_section = false;
        let mut out = String::new();
        for line in src.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                in_section = trimmed == header;
            }
            if in_section && trimmed.starts_with(&prefix) {
                continue;
            }
            out.push_str(line);
            out.push('\n');
        }
        out
    }

    /// Каждая обязательная секция, вырезанная из носителя, даёт отказ с её
    /// именем — без тихого дефолта из кода (сценарий «отсутствие ключа»).
    /// uwuwu#1798: секции — не `Option`, отсутствие ловит serde и называет
    /// поле в сообщении `missing field`.
    #[test]
    fn required_sections_missing_from_carrier_are_named_on_load() {
        let base = committed_config();
        for section in ["search", "pipeline", "api", "github", "blob", "bots"] {
            let edited = without_section(&base, section);
            assert_ne!(edited, base, "[{section}] не найден в носителе");
            let err =
                load_text(&edited).expect_err("отсутствие обязательной секции отклоняет загрузку");
            assert!(err.to_string().contains(section), "{section}: {err}");
        }
    }

    /// uwuwu#1798: отсутствие одного ключа обязательной секции — отказ
    /// с именем ключа (serde без дефолтов), не тихий дефолт из кода.
    #[test]
    fn missing_single_key_in_required_section_is_named_on_load() {
        let base = committed_config();
        for (section, key) in [
            ("pipeline", "stall_silence_ms"),
            ("search", "chunk_chars"),
            ("api", "title_max_chars"),
            ("github", "page_size"),
            ("blob", "max_bytes"),
            ("bots", "tg_poll_sec"),
        ] {
            let edited = without_assignment(&base, section, key);
            assert_ne!(edited, base, "[{section}] {key} не найден в носителе");
            let err = load_text(&edited).expect_err("пропущенный ключ отклоняет загрузку");
            assert!(err.to_string().contains(key), "[{section}] {key}: {err}");
        }
    }

    /// Старт-проверка полноты карт заменила снятый verbatim-канон: пропущенное
    /// назначение любого агента/алиаса называет ключ, а не падает позже в
    /// спавне. Ключи берутся из самого носителя — новый агент или алиас
    /// попадает под проверку без правки теста.
    #[test]
    fn missing_model_or_alias_assignment_is_named_on_load() {
        let base = committed_config();
        let table: toml::Value = toml::from_str(&base).expect("toml валиден");
        for (path, label) in [
            (["executor", "models"], "executor.models"),
            (["executor", "model_aliases"], "executor.model_aliases"),
        ] {
            let keys = table[path[0]][path[1]]
                .as_table()
                .unwrap_or_else(|| panic!("[{label}] — таблица"))
                .keys()
                .cloned()
                .collect::<Vec<_>>();
            assert!(!keys.is_empty(), "[{label}] пустая карта");
            for key in keys {
                let edited = without_assignment(&base, label, &key);
                assert_ne!(edited, base, "[{label}] {key} не найден в носителе");
                let err = load_text(&edited).expect_err("пропущенный ключ отклоняет загрузку");
                assert!(
                    err.to_string().contains(&format!("[{label}].{key}")),
                    "{label}.{key}: {err}"
                );
            }
        }
    }

    /// Проверка SigV4-границы на старте (uwuwu#1726): подпись не живёт
    /// дольше семи суток. Тест держит обе стороны границы: ровно семь
    /// суток загрузка принимает, семь суток плюс секунда — отказ с именем
    /// ключа. Значения не зависят от коммитнутого носителя.
    #[test]
    fn presign_ttl_sigv4_boundary_is_strict_on_load() {
        let seven_days = 7 * 24 * 60 * 60;
        load_with_override("presign_ttl_secs", "blob", toml::Value::Integer(seven_days))
            .expect("ровно семь суток — допустимая граница");
        let err = load_with_override(
            "presign_ttl_secs",
            "blob",
            toml::Value::Integer(seven_days + 1),
        )
        .expect_err("выше семи суток срок подписи отклоняется на старте");
        assert!(err.to_string().contains("presign_ttl_secs"), "{err}");
    }

    /// uwuwu#1798: `rest_per_page` — коридор 1..=100, как у page_size.
    #[test]
    fn rest_per_page_corridor_is_enforced_on_load() {
        let cfg = load_with_override("rest_per_page", "github", toml::Value::Integer(100))
            .expect("верхняя граница");
        assert_eq!(cfg.github.rest_per_page, 100);
        let err = load_with_override("rest_per_page", "github", toml::Value::Integer(101))
            .expect_err("выше границы");
        assert!(err.to_string().contains("rest_per_page"), "{err}");
    }

    /// Однострочная правка значения в носителе доезжает до загрузки с
    /// валидацией — `Config::load`, а не до голого `toml::from_str`. Тест не
    /// зашит на число: ожидание выводится из прочитанного значения.
    /// uwuwu#1798: вторая половина пути — `Config::snapshot()` и аксессор
    /// снимка — проверяется поток-локальным оверрайдом из этого же теста.
    #[test]
    fn one_line_value_edit_reaches_validated_config_load_without_value_pins() {
        let table: toml::Value = toml::from_str(&committed_config()).expect("toml валиден");
        let before = table["api"]["card_comments"]
            .as_integer()
            .expect("[api] card_comments — число");
        let edited_value = before + 1;
        let cfg = load_with_override("card_comments", "api", toml::Value::Integer(edited_value))
            .expect("конфиг грузится после правки");
        assert_eq!(
            cfg.api.card_comments, edited_value as usize,
            "значение приходит из файла, а не из литерала в коде"
        );
        // uwuwu#1798: звено Config -> snapshot -> аксессор. Общий снимок
        // не перезаписывается — оверрайд поток-локальный с гардом.
        let _guard = uwuwu_usecase::runtime_values::override_for_test(cfg.snapshot());
        assert_eq!(
            uwuwu_usecase::runtime_values::card_comments(),
            edited_value as usize,
            "правка TOML доезжает до потребителя через snapshot()"
        );
    }

    /// #1892 NFT-5: запись-владелец бакета без полей конвейера валидна и
    /// в план тика не попадает; смешанный набор — отказ старта.
    #[test]
    fn bucket_only_project_skips_tick_plan_and_mixed_fails() {
        let with_bucket = format!(
            "{}\n[[project]]\nname = \"bucket-only\"\n",
            committed_config()
        );
        let cfg = parse_test_config(&with_bucket).expect("конфиг парсится");
        cfg.validate().expect("запись-владелец бакета валидна");
        let plan = cfg.to_tick_plan().expect("план тика строится");
        assert!(
            plan.boards.iter().all(|b| b.project != "bucket-only"),
            "bucket-only не в плане тика: {:?}",
            plan.boards.iter().map(|b| &b.project).collect::<Vec<_>>()
        );

        let mixed = format!(
            "{}\n[[project]]\nname = \"mixed\"\nboard = \"Задачи mixed\"\n",
            committed_config()
        );
        let cfg = parse_test_config(&mixed).expect("конфиг парсится");
        let err = cfg.validate().expect_err("смешанный набор обязан отказать");
        assert!(err.to_string().contains("mixed"), "{err}");
    }

    /// #1892: [secrets] с нулевым кэшем — отказ старта; боевое значение
    /// прод-конфига (16 МиБ) пинится здесь, секция отсутствует в
    /// других конфигах — тулы откажут, старт жив.
    #[test]
    fn secrets_cache_zero_rejected_and_prod_carries_16mib() {
        let bad = committed_config().replace("cache_size_bytes = 16777216", "cache_size_bytes = 0");
        let cfg = parse_test_config(&bad).expect("конфиг парсится");
        assert!(cfg.validate().is_err(), "нулевой кэш обязан отказать");

        let prod = parse_test_config(&committed_config()).expect("прод-конфиг валиден");
        assert_eq!(
            prod.secrets.as_ref().map(|s| s.cache_size_bytes),
            Some(16_777_216),
            "прод-конфиг несёт [secrets] cache_size_bytes = 16 МиБ (#1892)"
        );
    }
}
