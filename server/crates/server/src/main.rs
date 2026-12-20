//! uwuwu-server — внешний слой контура uwuwu (hub#1133):
//! реализации портов (gh-hub, опенкод, PR-шлюз, state, часы) +
//! presentation (HTTP; MCP) + композиция. Структура: api/ executor/
//! github/ search/ wiki/ + main/config/state/clock/mockhub.
//! Зависимости: server → usecase → domain, только внутрь.

mod api;
mod board;
mod clock;
#[cfg(test)]
mod committed_configs_tests;
mod config;
mod db;
mod diag;
#[cfg(test)]
mod direct_tick_tests;
mod executor;
mod gherr;
#[cfg(test)]
mod gherr_tests;
mod gitea;
#[cfg(test)]
mod gitea_tests;
mod github;
mod mockhub;
mod prgate;
mod quota;
#[cfg(test)]
mod quota_tests;
mod s3;
mod search;
mod secrets;
#[cfg(test)]
mod sidecar_timeout_tests;
mod state;
mod state_pg;
mod state_pg_worker;
#[cfg(test)]
mod task_env_sh_tests;
mod wiki;

use config::{Config, ConfigError, ENV_CONFIG};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tracing_subscriber::EnvFilter;
use uwuwu_usecase::{Clock as _, ExecutorLoudness, IncidentLoudness, TaskBoardRepo, TickUseCase};

/// Разрешение капа спавнов: переменная окружения перебивает снимок
/// uwuwu#1798; нечисловое значение игнорируется (прежнее поведение).
fn spawn_cap_from(env: Option<String>, configured: usize) -> usize {
    env.and_then(|v| v.trim().parse().ok())
        .unwrap_or(configured)
}

/// Потери работы (#1980): одна потеря = эпизод. Порог 3 сталл-контура
/// здесь не годится — инстансы 04.12 разнесены на 86 мин.
const LOSS_SIGNAL_THRESHOLD: usize = 1;

#[derive(Debug, thiserror::Error)]
enum BootError {
    #[error("конфиг: {0}")]
    Config(#[from] ConfigError),
    #[error("runtime: {0}")]
    Runtime(String),
}

fn main() -> Result<(), BootError> {
    // JSON-логи (Railway ingest), уровень — env RUST_LOG (дефолт info)
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_target(false)
        .init();
    let config_path = std::env::var(ENV_CONFIG)
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("config.toml"));
    let cfg = Config::load(&config_path)?;
    let secrets = cfg.secrets()?;
    let plan = Arc::new(cfg.to_tick_plan().map_err(BootError::Runtime)?);
    tracing::info!(
        event = "server.started",
        mode = ?cfg.mode(),
        projects = plan.boards.len(),
        poll_sec = uwuwu_usecase::runtime_values::poll_sec(),
        config = %config_path.display(),
        "Server started"
    );
    // Срез A #1294: THP-контекст процесса — вердикт THP-пробы прямым
    // наблюдением (Railway-метрика = cgroup, THP раздувает cgroup-учёт).
    let thp = diag::snapshot();
    tracing::info!(
        event = "server.thp",
        thp = thp.thp.as_deref().unwrap_or("n/a"),
        anon_hugepages_kb = thp
            .anon_hugepages_kb
            .map(|v| v.to_string())
            .as_deref()
            .unwrap_or("n/a"),
        "THP snapshot"
    );
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| BootError::Runtime(e.to_string()))?;
    rt.block_on(run(cfg, secrets, plan, config_path))
        .map_err(BootError::Runtime)
}

/// Источник маршрутов из реестра устройств PG (#2475).
struct PgDeviceRoutes {
    board: Arc<board::PostgresBoard>,
}

#[async_trait::async_trait]
impl uwuwu_usecase::DeviceRouteSource for PgDeviceRoutes {
    async fn device_routes(&self) -> uwuwu_usecase::UsecaseResult<Vec<uwuwu_usecase::DeviceRoute>> {
        self.board.list_device_routes().await
    }
}

/// Memory-источник маршрутов стендов (#2475, UC-3): по умолчанию одна
/// зашитая запись `mock`, адрес — env `UWUWU_EXECUTOR_URL` (без него
/// мёртвый loopback-плейсхолдер — observe стартует без спавнов).
/// Мультистенды задают полный набор маршрутов env
/// `UWUWU_MEMORY_ROUTES_JSON` — JSON-массив
/// {name,url,is_default,enabled,projects}; битый JSON — громкий warn
/// и фолбэк на одиночную запись (стенд покраснеет на ассертах).
struct MemoryDeviceRoute {
    routes: Vec<uwuwu_usecase::DeviceRoute>,
}

#[derive(serde::Deserialize)]
struct MemoryRouteJson {
    name: String,
    url: String,
    #[serde(default)]
    is_default: bool,
    #[serde(default = "default_true_json")]
    enabled: bool,
    #[serde(default)]
    projects: Vec<String>,
}

fn default_true_json() -> bool {
    true
}

fn memory_routes() -> Vec<uwuwu_usecase::DeviceRoute> {
    if let Some(raw) = config::non_empty_env("UWUWU_MEMORY_ROUTES_JSON") {
        match serde_json::from_str::<Vec<MemoryRouteJson>>(&raw) {
            Ok(parsed) if !parsed.is_empty() => {
                return parsed
                    .into_iter()
                    .map(|r| uwuwu_usecase::DeviceRoute {
                        name: r.name,
                        url: r.url,
                        is_default: r.is_default,
                        enabled: r.enabled,
                        projects: r.projects,
                    })
                    .collect();
            }
            Ok(_) => tracing::error!(
                event = "devices.memory_routes_empty",
                "UWUWU_MEMORY_ROUTES_JSON пуст — фолбэк на одиночную запись mock"
            ),
            Err(e) => tracing::error!(
                event = "devices.memory_routes_invalid",
                error = %e,
                "UWUWU_MEMORY_ROUTES_JSON не парсится — фолбэк на одиночную запись mock"
            ),
        }
    }
    vec![uwuwu_usecase::DeviceRoute {
        name: "mock".to_string(),
        url: config::non_empty_env("UWUWU_EXECUTOR_URL")
            .unwrap_or_else(|| "http://127.0.0.1:1".to_string()),
        is_default: true,
        enabled: true,
        projects: Vec::new(),
    }]
}

#[async_trait::async_trait]
impl uwuwu_usecase::DeviceRouteSource for MemoryDeviceRoute {
    async fn device_routes(&self) -> uwuwu_usecase::UsecaseResult<Vec<uwuwu_usecase::DeviceRoute>> {
        Ok(self.routes.clone())
    }
}

/// Интервал поллинга реестра устройств динамическим роутером (#2475):
/// правка устройства в UI вступает в силу без рестарта за ≤15 с.
const DEVICE_REFRESH_SECS: u64 = 15;

/// Boot-pass актуализации снимка MCP (#2658, ветка A; санкция S1
/// владельца 16.12.2026): по distinct-директориям живого журнала
/// сессий каждого исполнителя — connect-refresh локаций со
/// stale-watermark. Бюджет: суммарный дедлайн 60 c от старта;
/// per-location — поллинг префлайта (10 c), плюс при connect-404
/// подтверждающий GET с добором до 5 с и второй connect, мёртвые
/// каталоги — в постоянный реестр пропуска без HTTP (#2684).
/// Локации за дедлайном откладываются событием со списком и
/// добираются префлайтом при первом спавне; мёртвая локация на
/// недоказанной базе остаётся громким Session до первого watermark
/// базы. Ошибки листинга/локации boot не блокируют (warn + дальше):
/// свежий снимок — не условие старта, а условие спавна.
async fn mcp_surface_boot_pass(
    sessions: &uwuwu_usecase::SessionRouter,
    surface_store: &Arc<dyn uwuwu_usecase::McpSurfaceStore>,
) {
    const DEADLINE: Duration = Duration::from_secs(60);
    let started = std::time::Instant::now();
    // Листинг журнала — внутри того же суммарного окна: мёртвый, но
    // маршрутизируемый serve не должен держать boot дольше дедлайна.
    let per_executor = match tokio::time::timeout(DEADLINE, sessions.list_sessions_per_executor())
        .await
    {
        Ok(listing) => listing,
        Err(_elapsed) => {
            tracing::warn!(
                event = "mcp_surface.boot_pass_listing_timeout",
                elapsed_ms = started.elapsed().as_millis() as u64,
                "листинг сессий не уложился в дедлайн boot-pass — локации доберёт префлайт при спавне"
            );
            return;
        }
    };
    let mut applied = 0usize;
    let mut fresh = 0usize;
    let mut skipped_dead = 0usize;
    let mut deferred: Vec<String> = Vec::new();
    for (name, listing) in &per_executor {
        let infos = match listing {
            Ok(infos) => infos,
            Err(e) => {
                tracing::warn!(
                    event = "mcp_surface.boot_pass_listing_failed",
                    executor = %name,
                    error = %e,
                    "листинг сессий исполнителя недостижим — boot-pass пропускает исполнителя"
                );
                continue;
            }
        };
        let Some(gateway) = sessions.gateway_by_executor(name) else {
            continue;
        };
        let counts = mcp_surface_boot_pass_executor(&gateway, name, infos, started, DEADLINE).await;
        applied += counts.applied;
        fresh += counts.fresh;
        skipped_dead += counts.skipped_dead;
        deferred.extend(counts.deferred);
    }
    // Отметки мёртвых за проход — одним персистом (#2684).
    surface_store.mcp_surface_flush_dead();
    tracing::info!(
        event = "mcp_surface.boot_pass_done",
        applied,
        fresh,
        skipped_dead,
        deferred = deferred.len(),
        elapsed_ms = started.elapsed().as_millis() as u64,
        "boot-pass поверхности MCP завершён"
    );
    if !deferred.is_empty() {
        tracing::warn!(
            event = "mcp_surface.boot_pass_deferred",
            deferred = ?deferred,
            "локации за дедлайном boot-pass — доберёт префлайт при первом спавне"
        );
    }
}

/// Счётчики одного исполнителя boot-pass (#2684): именованная
/// структура вместо позиционного кортежа из трёх usize.
struct BootPassCounts {
    applied: usize,
    fresh: usize,
    skipped_dead: usize,
    deferred: Vec<String>,
}

/// Один исполнитель boot-pass (#2658): distinct-директории его
/// журнала в порядке журнала; за дедлайном — в отложенные.
async fn mcp_surface_boot_pass_executor(
    gateway: &uwuwu_usecase::Gateway,
    name: &str,
    infos: &[uwuwu_usecase::SessionInfo],
    started: std::time::Instant,
    deadline: Duration,
) -> BootPassCounts {
    let mut applied = 0usize;
    let mut fresh = 0usize;
    let mut skipped_dead = 0usize;
    let mut deferred: Vec<String> = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for info in infos {
        let dir = info.directory.as_str();
        if dir.is_empty() || seen.contains(&dir) {
            continue;
        }
        seen.push(dir);
        let Some(remaining) = deadline.checked_sub(started.elapsed()) else {
            deferred.push(format!("{name}:{dir}"));
            continue;
        };
        match tokio::time::timeout(remaining, gateway.mcp_surface_refresh(dir)).await {
            Ok(Ok(uwuwu_usecase::McpSurfaceOutcome::Transitioned)) => applied += 1,
            Ok(Ok(uwuwu_usecase::McpSurfaceOutcome::Fresh)) => fresh += 1,
            Ok(Ok(uwuwu_usecase::McpSurfaceOutcome::SkippedDead)) => skipped_dead += 1,
            Ok(Err(e)) => tracing::warn!(
                event = "mcp_surface.boot_pass_location_failed",
                executor = %name,
                directory = dir,
                error = %e,
                "переход локации не выполнен — доберёт префлайт при спавне"
            ),
            Err(_elapsed) => deferred.push(format!("{name}:{dir}")),
        }
    }
    BootPassCounts {
        applied,
        fresh,
        skipped_dead,
        deferred,
    }
}

/// Композиция роутера «проект → устройство» (#1203, #2475):
/// маршруты — реестр устройств (PG: фоновый поллинг; memory: одна
/// стендовая запись), конфиг маршрутов не несёт. Basic-пароль и
/// гейт-кука общие из env (UWUWU_OPENCODE_PASSWORD); спавн-бюджет —
/// один на все гейтвеи; UWUWU_SPAWNS_MAX_PER_HOUR=0 — kill-switch.
async fn build_sessions(
    secrets: &config::Secrets,
    clock: Arc<dyn uwuwu_usecase::Clock>,
    pg_hub: Option<Arc<board::PostgresBoard>>,
    surface_store: Arc<dyn uwuwu_usecase::McpSurfaceStore>,
) -> Result<Arc<uwuwu_usecase::SessionRouter>, String> {
    let spawn_cap = spawn_cap_from(
        std::env::var("UWUWU_SPAWNS_MAX_PER_HOUR").ok(),
        uwuwu_usecase::runtime_values::spawns_max_per_hour(),
    );
    let shared_budget = Arc::new(std::sync::Mutex::new(uwuwu_domain::SpawnBudget::new(
        spawn_cap,
        uwuwu_usecase::runtime_values::spawn_budget_window_ms(),
    )));
    let password = secrets.opencode_password.clone().unwrap_or_default();
    let gate_cookie = secrets.opencode_gate_cookie.clone();
    let factory: uwuwu_usecase::GatewayFactory =
        Arc::new(move |_name: &str, url: &str| -> uwuwu_usecase::Gateway {
            let raw: Arc<dyn uwuwu_usecase::AgentSessionGateway> = Arc::new(
                executor::OpencodeClient::new(
                    url.to_string(),
                    password.clone(),
                    gate_cookie.clone(),
                )
                .with_surface_store(surface_store.clone()),
            );
            Arc::new(executor::BudgetedSessions::with_shared(
                raw,
                shared_budget.clone(),
                clock.clone(),
            ))
        });
    let (source, dynamic_pg): (Arc<dyn uwuwu_usecase::DeviceRouteSource>, bool) = match &pg_hub {
        Some(pg) => (Arc::new(PgDeviceRoutes { board: pg.clone() }), true),
        None => (
            Arc::new(MemoryDeviceRoute {
                routes: memory_routes(),
            }),
            false,
        ),
    };
    let router = Arc::new(uwuwu_usecase::SessionRouter::dynamic(source, factory));
    if let Err(e) = router.refresh().await {
        tracing::warn!(
            event = "devices.first_refresh_failed",
            error = %e,
            "первый снимок реестра устройств не собран — спавны заглушены до следующего поллинга"
        );
    }
    tracing::info!(
        event = "devices.router_ready",
        devices = router.executors_total(),
        "роутер устройств собран"
    );
    if dynamic_pg {
        let refresher = router.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(DEVICE_REFRESH_SECS));
            loop {
                tick.tick().await;
                if let Err(e) = refresher.refresh().await {
                    tracing::warn!(
                        event = "devices.refresh_failed",
                        error = %e,
                        "пересборка снимка реестра не удалась — прежний снимок сохранён"
                    );
                }
            }
        });
    }
    Ok(router)
}

/// Карты моделей memory-режима (#2475): стендовый источник — env
/// `UWUWU_MEMORY_MODELS_JSON` {aliases,assignments}, иначе синтетические
/// значения тестовой фикстуры usecase. Битый env — отказ старта.
fn memory_spawn_models(peak_provider: &str) -> Result<uwuwu_usecase::SpawnModels, String> {
    #[derive(serde::Deserialize)]
    struct MemoryModelsJson {
        aliases: HashMap<String, String>,
        assignments: HashMap<String, String>,
    }
    if let Some(raw) = config::non_empty_env("UWUWU_MEMORY_MODELS_JSON") {
        let parsed: MemoryModelsJson =
            serde_json::from_str(&raw).map_err(|e| format!("UWUWU_MEMORY_MODELS_JSON: {e}"))?;
        return uwuwu_usecase::SpawnModels::from_config(
            &parsed.aliases,
            &parsed.assignments,
            peak_provider,
        );
    }
    // Значения — единый источник фикстуры usecase (#2629); назначения
    // карты остаются инлайн здесь и в `test_assignments` usecase.
    let aliases: HashMap<String, String> = [
        ("flash", uwuwu_usecase::TEST_FIXTURE_FLASH_MODEL),
        ("common", uwuwu_usecase::TEST_FIXTURE_COMMON_MODEL),
        ("smart", uwuwu_usecase::TEST_FIXTURE_SMART_MODEL),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let assignments: HashMap<String, String> = [
        ("default", "common"),
        ("developer", "flash"),
        ("plan-reviewer", "smart"),
        ("code-quality-reviewer", "smart"),
        ("tester", "flash"),
        ("test-reviewer", "smart"),
        ("analyst", "common"),
        ("analyst-reviewer", "common"),
        ("dreamer", "smart"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    uwuwu_usecase::SpawnModels::from_config(&aliases, &assignments, peak_provider)
}

/// Blob-канал (#1292): приватный бакет Tigris через env UWUWU_S3_*.
/// Частично заданы — тулы дают громкий отказ с перечнем недостающих
/// (ADR-010); кривые значения — громкая ошибка старта через Result
/// (конвенция бута main → BootError, без panic в бут-пути).
fn build_blob_usecase(blob: &config::BlobCfg) -> Result<Arc<uwuwu_usecase::BlobUseCase>, String> {
    let missing: Vec<String> = s3::S3_ENV_NAMES
        .iter()
        .filter(|name| config::non_empty_env(name).is_none())
        .map(|name| (*name).to_string())
        .collect();
    if !missing.is_empty() {
        return Ok(Arc::new(uwuwu_usecase::BlobUseCase::missing(
            missing,
            uwuwu_usecase::BlobLimits {
                max_bytes: blob.max_bytes,
                presign_ttl_secs: blob.presign_ttl_secs,
                presign_put_ttl_secs: blob.presign_put_ttl_secs,
                attachment_max_bytes: blob.attachment_max_bytes,
                attachment_gc_ttl_secs: blob.attachment_gc_ttl_secs,
            },
        )));
    }
    let config = s3::TigrisConfig {
        // Все пять проверены выше — env не меняется в рантайме.
        endpoint: config::non_empty_env("UWUWU_S3_ENDPOINT").unwrap_or_default(),
        region: config::non_empty_env("UWUWU_S3_REGION").unwrap_or_default(),
        bucket: config::non_empty_env("UWUWU_S3_BUCKET").unwrap_or_default(),
        access_key: config::non_empty_env("UWUWU_S3_ACCESS_KEY").unwrap_or_default(),
        secret: config::non_empty_env("UWUWU_S3_SECRET").unwrap_or_default(),
        max_bytes: blob.max_bytes,
        presign_ttl_secs: blob.presign_ttl_secs,
        presign_put_ttl_secs: blob.presign_put_ttl_secs,
        put_sign_ttl_secs: blob.put_sign_ttl_secs,
        attachment_max_bytes: blob.attachment_max_bytes,
        attachment_gc_ttl_secs: blob.attachment_gc_ttl_secs,
    };
    let store = s3::TigrisBlobStore::new(config)?;
    Ok(Arc::new(uwuwu_usecase::BlobUseCase::ready(
        Arc::new(store),
        uwuwu_usecase::BlobLimits {
            max_bytes: blob.max_bytes,
            presign_ttl_secs: blob.presign_ttl_secs,
            presign_put_ttl_secs: blob.presign_put_ttl_secs,
            attachment_max_bytes: blob.attachment_max_bytes,
            attachment_gc_ttl_secs: blob.attachment_gc_ttl_secs,
        },
    )))
}

/// Хранилище секретов (#1892): секции `[secrets]` нет — Missing (тулы
/// отказывают громко); файл не открылся — Broken (сервер стартует, файл
/// не перезаписывается); проекты-бакеты — все `[[project]]` конфига,
/// включая записи-владельцы без конвейера (NFT-4).
fn build_secrets_usecase(
    cfg: &Config,
    config_path: &std::path::Path,
    upload: Option<(Arc<dyn uwuwu_usecase::BlobStore>, uwuwu_usecase::BlobLimits)>,
) -> Arc<uwuwu_usecase::SecretsUseCase> {
    let projects: Vec<String> = cfg
        .project
        .iter()
        .map(|p| p.name.trim().to_string())
        .collect();
    let Some(section) = &cfg.secrets else {
        return Arc::new(uwuwu_usecase::SecretsUseCase::missing(projects));
    };
    let path = cfg.state_path(config_path).with_file_name("secrets.redb");
    // Родительский каталог может отсутствовать на свежем вложенном
    // UWUWU_STATE_PATH (создаст его только первый сейв state): создать
    // заранее, иначе стор уйдёт в Broken до следующего рестарта (#1892 review).
    if let Some(parent) = path.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            tracing::warn!(
                event = "secrets.store_broken",
                path = %parent.display(),
                reason = %e,
                "каталог хранилища секретов не создан: тулы будут отказывать"
            );
        }
    }
    match secrets::RedbSecretStore::open(&path, section.cache_size_bytes, projects.clone()) {
        Ok(store) => {
            tracing::info!(
                event = "secrets.store_open",
                path = %path.display(),
                cache_size_bytes = section.cache_size_bytes,
                projects = projects.len(),
                "хранилище секретов открыто"
            );
            let uc = Arc::new(uwuwu_usecase::SecretsUseCase::ready(
                Arc::new(store),
                projects,
            ));
            // Файловый режим (#2621): стадия загрузки — тот же blob-носитель.
            if let Some((store, limits)) = upload {
                uc.attach_blob_store(store, limits);
            }
            uc
        }
        Err(reason) => {
            tracing::error!(
                event = "secrets.store_broken",
                path = %path.display(),
                reason = %reason,
                "хранилище секретов не открыто: secret_* тулы будут отказывать, файл не тронут"
            );
            Arc::new(uwuwu_usecase::SecretsUseCase::broken(reason, projects))
        }
    }
}

/// Проводка носителя задач: memory (стенд) | postgres (прод) и пул.
struct BoardWiring {
    board: Arc<dyn uwuwu_usecase::TaskBoardRepo>,
    field_store: Arc<dyn uwuwu_usecase::IssueFieldStore>,
    memory_hub: Option<Arc<mockhub::MemoryHub>>,
    pg_hub: Option<Arc<board::PostgresBoard>>,
    pg_pool: Option<deadpool_postgres::Pool>,
    /// Wakeup тиклупа (#2348): у PG-доски общий с тиком, у остальных —
    /// никем не держимый инстанс (чистый таймер прежнего поведения).
    wake: board::wakeup::TickWakeup,
}

/// Сборка доски и пула PostgreSQL (вынесено из run(), гейт размеров).
async fn build_board_wiring(
    secrets: &config::Secrets,
    plan: &uwuwu_usecase::TickPlan,
) -> Result<BoardWiring, String> {
    let use_memory_hub = config::hub_memory_env().map_err(|e| e.to_string())?;
    let memory_hub: Option<Arc<mockhub::MemoryHub>> = if use_memory_hub {
        Some(Arc::new(mockhub::MemoryHub::from_env()))
    } else {
        None
    };
    // Пул PostgreSQL собирается до доски: доска задач (#1531) и вики
    // делят один инстанс и пул.
    let pg_pool: Option<deadpool_postgres::Pool> = if memory_hub.is_some() {
        None
    } else {
        let pool = db::open_pool(&secrets.database_url).map_err(|e| e.to_string())?;
        db::migrations::migrate(&secrets.database_url)
            .await
            .map_err(|e| e.to_string())?;
        Some(pool)
    };
    let mut pg_hub: Option<Arc<board::PostgresBoard>> = None;
    let wake = board::wakeup::TickWakeup::new();
    let (board, field_store): (
        Arc<dyn uwuwu_usecase::TaskBoardRepo>,
        Arc<dyn uwuwu_usecase::IssueFieldStore>,
    ) = match &memory_hub {
        Some(mem) => {
            tracing::info!(event = "hub.memory", "Хаб: memory (мок-E2E стенд)");
            (
                mem.clone() as Arc<dyn uwuwu_usecase::TaskBoardRepo>,
                mem.clone() as Arc<dyn uwuwu_usecase::IssueFieldStore>,
            )
        }
        None => {
            let pool = pg_pool.clone().expect("pg pool собран вне memory-режима");
            let boards_cfg: Vec<(String, String)> = plan
                .boards
                .iter()
                .map(|b| (b.project.clone(), b.board.clone()))
                .collect();
            let pg =
                Arc::new(board::PostgresBoard::new(pool, boards_cfg).with_wakeup(wake.clone()));
            pg_hub = Some(pg.clone());
            tracing::info!(event = "hub.postgres", "Хаб: postgres (#1531)");
            (
                pg.clone() as Arc<dyn uwuwu_usecase::TaskBoardRepo>,
                pg as Arc<dyn uwuwu_usecase::IssueFieldStore>,
            )
        }
    };
    Ok(BoardWiring {
        board,
        field_store,
        memory_hub,
        pg_hub,
        pg_pool,
        wake,
    })
}

struct ToolHubParts {
    task_writer: Arc<uwuwu_usecase::TaskWriteUseCase>,
    blobs_usecase: Arc<uwuwu_usecase::BlobUseCase>,
    attachments_usecase: Arc<uwuwu_usecase::AttachmentUseCase>,
    secrets_usecase: Arc<uwuwu_usecase::SecretsUseCase>,
    task_view: Arc<uwuwu_usecase::TaskView>,
    goals_view: Arc<uwuwu_usecase::GoalsView>,
    wiki: Arc<dyn uwuwu_usecase::WikiRepo>,
    questions: Arc<uwuwu_usecase::QuestionsUseCase>,
    clock: Arc<dyn uwuwu_usecase::Clock>,
    sessions: Arc<uwuwu_usecase::SessionRouter>,
    search_usecase: Arc<uwuwu_usecase::SearchUseCase>,
    spawn_models: Arc<uwuwu_usecase::SpawnModels>,
    projects_checkout: std::collections::HashMap<String, String>,
    /// Кэшированный PR-шлюз (#2439): тот же инстанс, что у тика автомержа.
    prs: Arc<uwuwu_usecase::CachedPrGateway>,
    /// Карта «проект → repo» для `pr_status` (#2439).
    project_repos: std::collections::HashMap<String, String>,
    cup: usize,
    state: Arc<dyn uwuwu_usecase::CronStateStore>,
}

/// Сборка ToolHub (вынесено из run() под гейт сложности, раунд 3).
#[allow(clippy::too_many_arguments)]
fn build_tool_hub(
    parts: ToolHubParts,
) -> (
    Arc<api::ToolHub>,
    Arc<uwuwu_usecase::TaskWriteUseCase>,
    Arc<uwuwu_usecase::CronUseCase>,
) {
    let ToolHubParts {
        task_writer,
        blobs_usecase,
        attachments_usecase,
        secrets_usecase,
        task_view,
        goals_view,
        wiki,
        questions,
        clock,
        sessions,
        search_usecase,
        spawn_models,
        projects_checkout,
        prs,
        project_repos,
        cup,
        state,
    } = parts;
    let writer_for_ui = task_writer.clone();
    let crons_usecase = Arc::new(uwuwu_usecase::CronUseCase::new(
        wiki.clone(),
        sessions.clone(),
        clock.clone(),
        spawn_models.clone(),
        projects_checkout,
        cup,
        state.clone(),
        // MCP-инстанс учёт читает, сбоев не сигналит
    ));
    let tool_hub = Arc::new(api::ToolHub {
        blobs: blobs_usecase,
        attachments: attachments_usecase,
        secrets: secrets_usecase,
        tasks: task_view,
        goals: goals_view,
        docs: Arc::new(uwuwu_usecase::DocsView::new(wiki.clone())),
        grep: Arc::new(uwuwu_usecase::DocsGrepUseCase { wiki: wiki.clone() }),
        person: Arc::new(uwuwu_usecase::PersonView::new(wiki.clone())),
        writer: task_writer,
        questions,
        wiki: wiki.clone(),
        sessions: sessions.clone(),
        search: search_usecase.clone(),
        crons: crons_usecase.clone(),
        prs: Some(prs),
        project_repos,
    });
    (tool_hub, writer_for_ui, crons_usecase)
}

/// Сборка сайдкаров тика (вынесено из run() под гейт сложности, раунд 4).
/// Поля конфига, читаемые сборкой сайдкаров (вид cfg из run()).
struct SidecarCfgView {
    env_gc_hours: u32,
    env_gc_observe: bool,
    pipeline: config::PipelineCfg,
    compact: Option<config::CompactCfg>,
}

struct SidecarDeps {
    boards_info: Vec<(String, String, String)>,
    wiki: Arc<dyn uwuwu_usecase::WikiRepo>,
    sessions: Arc<uwuwu_usecase::SessionRouter>,
    clock: Arc<dyn uwuwu_usecase::Clock>,
    spawn_models: Arc<uwuwu_usecase::SpawnModels>,
    plan: Arc<uwuwu_usecase::TickPlan>,
    state: Arc<state::StateStore>,
    board: Arc<dyn uwuwu_usecase::TaskBoardRepo>,
    usecase: Arc<uwuwu_usecase::TickUseCase>,
    semantic_backend: Option<Arc<dyn uwuwu_usecase::SemanticBackend>>,
    env_gc_hours: u32,
    env_gc_observe: bool,
    pipeline: config::PipelineCfg,
    compact: Option<config::CompactCfg>,
}

fn build_sidecars(deps: SidecarDeps) -> Vec<Sidecar> {
    let SidecarDeps {
        boards_info,
        wiki,
        sessions,
        clock,
        spawn_models,
        plan,
        state,
        board,
        usecase,
        semantic_backend,
        env_gc_hours,
        env_gc_observe,
        pipeline,
        compact,
    } = deps;
    let cfg = SidecarCfgView {
        env_gc_hours,
        env_gc_observe,
        pipeline,
        compact,
    };
    let mut sidecars: Vec<Sidecar> = Vec::new();
    // observe — полностью без мутаций: сайдкары (кроны/триаж/дример/семантика)
    // не исполняются, решения видны только в логе основного тика
    let is_observe = matches!(plan.mode, uwuwu_usecase::Mode::Observe);
    if is_observe {
        tracing::info!(
            event = "sidecars.observe_mode",
            "observe: кроны/триаж/дример/семантика не исполняются"
        );
    }
    {
        // Кроны: один глобальный sidecar — раскладка /cron (#1214):
        // мастера cron/<имя>/README.md несут fm project, связка с
        // [[project]] (роутинг executor + checkout) — карта из конфига;
        // учёт ранов — state-секция crons, сбои — в лог (#2349)
        let projects_map: std::collections::HashMap<String, String> = boards_info
            .iter()
            .map(|(project, _, checkout)| (project.clone(), checkout.clone()))
            .collect();
        let cron = Arc::new(uwuwu_usecase::CronUseCase::new(
            wiki.clone(),
            sessions.clone(),
            clock.clone(),
            spawn_models.clone(),
            projects_map,
            plan.policy.cup,
            state.clone(),
        ));

        sidecars.push(Sidecar {
            name: "cron".to_string(),
            timeout: Some(sidecar_timeout()),
            tick: Box::new(move || {
                let cron = cron.clone();
                Box::pin(async move {
                    if is_observe {
                        return Ok(());
                    }
                    cron.tick().await.map(|_| ())
                })
            }),
        });
    }
    // Автокомпакт (#1221 + #1607 срез 4): секция [compact] конфига;
    // отсутствует — off (safe default). Пороги — ms-арифметика поверх
    // минутных полей секции. Одна политика — два потребителя: проход
    // ботов и проход мастер-сессий аналитики (доля 40% — санкция
    // владельца 26.11 в #1676: flash ~192k, 5.4 ~312k).
    let compact_policy: Option<uwuwu_usecase::compact::CompactPolicy> =
        cfg.compact
            .clone()
            .map(|c| uwuwu_usecase::compact::CompactPolicy {
                idle_ms: c.idle_min * 60_000,
                min_context_pct: c.min_context_pct,
                cooldown_ms: c.cooldown_min * 60_000,
            });
    {
        // аналитика (#1135, замена триажа): волны со всех досок; дример — чекаут первой
        let analyst_boards: Vec<uwuwu_usecase::AnalystBoard> = boards_info
            .iter()
            .map(
                |(project, board_title, checkout)| uwuwu_usecase::AnalystBoard {
                    project: project.clone(),
                    board: board_title.clone(),
                    checkout: checkout.clone(),
                },
            )
            .collect();
        let analyst = Arc::new(uwuwu_usecase::AnalystUseCase {
            board: board.clone(),
            boards: analyst_boards.clone(),
            sessions: sessions.clone(),
            state: state.clone(),
            clock: clock.clone(),
            models: spawn_models.clone(),
            cup: plan.policy.cup,
            peak: plan.policy.peak,
            compact: compact_policy,
        });
        let analyst_review = Arc::new(uwuwu_usecase::AnalystReviewUseCase {
            board: board.clone(),
            boards: analyst_boards,
            sessions: sessions.clone(),
            state: state.clone(),
            clock: clock.clone(),
            models: spawn_models.clone(),
            cup: plan.policy.cup,
            compact: cfg
                .compact
                .clone()
                .map(|c| uwuwu_usecase::compact::CompactPolicy {
                    idle_ms: c.idle_min * 60_000,
                    min_context_pct: c.min_context_pct,
                    cooldown_ms: c.cooldown_min * 60_000,
                }),
        });
        let dreamer = Arc::new(uwuwu_usecase::DreamerUseCase {
            sessions: sessions.clone(),
            state: state.clone(),
            clock: clock.clone(),
            models: spawn_models.clone(),
            checkout: boards_info
                .first()
                .map(|(_, _, checkout)| checkout.clone())
                .unwrap_or_default(),
            cup: plan.policy.cup,
            peak: plan.policy.peak,
            // Задачный ран (#1956): строки всех досок, метки Done-циклов в
            // том же state; сессии задач опознаются по env-корням конфига.
            tasks: Some(uwuwu_usecase::TaskDreamerDeps {
                board: board.clone(),
                boards: plan
                    .boards
                    .iter()
                    .map(|b| uwuwu_usecase::DreamerBoard {
                        project: b.project.clone(),
                        board: b.board.clone(),
                        checkout: b.checkout.clone(),
                        env_root: b.env_root.clone(),
                    })
                    .collect(),
                state: state.clone(),
            }),
        });
        sidecars.push(Sidecar {
            name: "analys".into(),
            timeout: Some(sidecar_timeout()),
            tick: Box::new(move || {
                let a = analyst.clone();
                Box::pin(async move {
                    if is_observe {
                        return Ok(());
                    }
                    a.tick().await.map(|_| ())
                })
            }),
        });
        sidecars.push(Sidecar {
            name: "analys-review".into(),
            timeout: Some(sidecar_timeout()),
            tick: Box::new(move || {
                let r = analyst_review.clone();
                Box::pin(async move {
                    if is_observe {
                        return Ok(());
                    }
                    r.tick().await.map(|_| ())
                })
            }),
        });
        sidecars.push(Sidecar {
            name: "dreamer".into(),
            timeout: Some(sidecar_timeout()),
            tick: Box::new(move || {
                let d = dreamer.clone();
                Box::pin(async move {
                    if is_observe {
                        return Ok(());
                    }
                    d.tick().await.map(|_| ())
                })
            }),
        });
    }
    // env-gc (#1431): снос env терминальных строк по доскам конфига.
    // Отдельная tokio-задача, не Sidecar: rm мульти-ГБ каталогов идёт
    // за 120-секундным капом сайдкар-тика. env_gc_hours = 0 — kill-switch:
    // задача вообще не заводится; observe-гейт — до live-флипа (срез 4).
    if cfg.env_gc_hours > 0 {
        let gc_observe = is_observe || cfg.env_gc_observe;
        tokio::spawn(env_gc_loop(EnvGcLoopArgs {
            usecase: usecase.clone(),
            boards: plan.boards.clone(),
            clock: clock.clone(),
            hours: cfg.env_gc_hours,
            observe: gc_observe,
            poll_sec: uwuwu_usecase::runtime_values::poll_sec(),
            pipeline: cfg.pipeline.clone(),
            task_dreams: state.clone(),
        }));
        tracing::info!(
            event = "env.gc.enabled",
            hours = cfg.env_gc_hours,
            observe = gc_observe,
            boards = plan.boards.len(),
            "env-gc: снос env терминальных строк включён"
        );
    }

    if let Some(backend) = semantic_backend.clone() {
        let clock2 = clock.clone();

        // На локальной Ollama квотных 429 больше нет (#1687): отказ прохода
        // (предохранитель единиц uwuwu#2773 или фатальный источник) — пауза
        // [search] sync_backoff_ms (минуты), чтобы не долбить лежащий релей.
        let backoff_until = Arc::new(std::sync::Mutex::new(0u64));
        sidecars.push(Sidecar {
            name: "semantic-sync".into(),
            timeout: None,
            tick: Box::new(move || {
                let b = backend.clone();
                let clock = clock2.clone();
                let backoff = backoff_until.clone();
                Box::pin(async move {
                    if is_observe {
                        return Ok(());
                    }
                    let now = clock.now_ms();
                    if now < *backoff.lock().expect("backoff lock") {
                        return Ok(());
                    }
                    // Емкостный гард тика: docs/sync, бюджет из конфига
                    // (uwuwu#1726), квотных гейтов нет (#1687). semantic-sync
                    // идёт до завершения (#1730); остальные сайдкары ограничены
                    // `[pipeline] sidecar_timeout_ms`.
                    match b.sync_index(search::semantic_sync_budget()).await {
                        Ok(_) => Ok(()),
                        Err(e) => {
                            let until = now + uwuwu_usecase::runtime_values::sync_backoff_ms();
                            *backoff.lock().expect("backoff lock") = until;
                            tracing::warn!(event = "semantic.backoff",
                                until_ms = until, error = %e,
                                "Semantic sync: отказ, тишина до until_ms ([search] sync_backoff_ms)");
                            Ok(())
                        }
                    }
                })
            }),
        });
    }
    sidecars
}

async fn run(
    cfg: Config,
    secrets: config::Secrets,
    plan: Arc<uwuwu_usecase::TickPlan>,
    config_path: PathBuf,
) -> Result<(), String> {
    let wiring = build_board_wiring(&secrets, &plan).await?;
    let board = wiring.board;
    let field_store = wiring.field_store;
    let memory_hub = wiring.memory_hub;
    let pg_hub = wiring.pg_hub;
    let pg_pool = wiring.pg_pool;
    let wake = wiring.wake;
    // Исполнители и роутер «проект → executor» (#1203)
    let clock = Arc::new(clock::SystemClock);
    let state_path = cfg.state_path(&config_path);
    // Бэкенд состояния (#2347 С4): прод (database_url задан) — PostgreSQL
    // server_state с boot-миграцией файла; memory-стенды — прежний JSON.
    // Строится ДО build_sessions: фабрика клиентов получает watermark-
    // стор поверхности MCP (#2658) тем же StateStore.
    let state_store = if secrets.database_url.is_empty() {
        state::StateStore::load(state_path, clock.clone())
    } else {
        state::StateStore::load_pg(&secrets.database_url, state_path, clock.clone())
            .map_err(|e| format!("state pg load: {e}"))?
    };
    let state = Arc::new(state_store);
    let sessions = build_sessions(
        &secrets,
        clock.clone(),
        pg_hub.clone(),
        state.clone() as Arc<dyn uwuwu_usecase::McpSurfaceStore>,
    )
    .await?;
    // PR-гейт: диспетчер по хосту PR-URL — GitHub + Gitea (#1269);
    // кэш проб (#2439) шарится между тиком автомержа и MCP-тулом
    // pr_status — одна проба на TTL-окно на весь флот.
    // Один экземпляр GitHub-шлюза: PR-гейт и watcher красного master
    // (#2492) шарят defer-гейт квоты — клон дешёв (Client+Arc).
    let gh_gateway = github::GhPrGateway::new(secrets.gh_token.clone());
    let routed: Arc<dyn uwuwu_usecase::PrGateway> = Arc::new(prgate::RoutedPrGateway::new(
        gh_gateway.clone(),
        gitea::GiteaPrGateway::new(secrets.gitea_tokens.clone()),
    ));
    let prs_cached = Arc::new(uwuwu_usecase::CachedPrGateway::new(routed));
    let prs: Arc<dyn uwuwu_usecase::PrGateway> = prs_cached.clone();
    // Два слоя карты моделей (#1684, #2475 спавн-settings в реестре):
    // алиасы несут raw, агенты ссылаются на алиас. PG-режим — из
    // spawn_settings; memory — стендовая фикстура. Ошибка любого
    // слоя — отказ старта, не тихий фоллбэк.
    let spawn_models = Arc::new(match &pg_hub {
        Some(pg) => {
            let (aliases, fallbacks, assignments) = pg
                .get_spawn_settings()
                .await
                .map_err(|e| e.to_string())?
                .ok_or_else(|| {
                    "spawn_settings: строка не найдена (миграция V13 не применена?)".to_string()
                })?;
            uwuwu_usecase::SpawnModels::from_config_with_fallbacks(
                &aliases,
                &fallbacks,
                &assignments,
                &cfg.pipeline.peak_provider,
            )
            .map_err(|e| e.to_string())?
        }
        None => memory_spawn_models(&cfg.pipeline.peak_provider).map_err(|e| e.to_string())?,
    });
    // Проба квоты подписки провайдера (#1477): opt-in владельца ([quota]).
    // Секция без ключа-env — громкий старт-отказ (прецедент по секции):
    // включённая секция молча без ключа — «док врёт»).
    let quota: Option<Arc<dyn uwuwu_usecase::QuotaProbe>> = match cfg.quota.as_ref() {
        Some(q) => {
            let probe = quota::quota_probe_from_cfg(q).map_err(|e| e.to_string())?;
            tracing::info!(
                event = "quota.enabled",
                base_url = %q.base_url,
                "Проба квоты включена: лимитная тишина сталл-детекта без эскалации"
            );
            Some(probe)
        }
        None => None,
    };
    // Проба доставки ветки (#2610): доска → (проект, чекаут) из плана,
    // Gateway резолвится роутером по проекту в момент пробы; бюджет
    // shell — отдельный короткий PROBE_DEADLINE_MS (fetch + rev-list,
    // не env-gc дедлайн вердиктов). Один Arc едет в PG-доску (её
    // delivery_probe() отдаёт основному пути писателя и PG-restore).
    let delivery_probe: Arc<dyn uwuwu_usecase::BranchDeliveryProbe> = {
        let probe_boards: std::collections::HashMap<
            String,
            uwuwu_usecase::branch_probe::BoardProbeCtx,
        > = plan
            .boards
            .iter()
            .map(|b| {
                (
                    b.board.clone(),
                    uwuwu_usecase::branch_probe::BoardProbeCtx {
                        project: b.project.clone(),
                        checkout: b.checkout.clone(),
                        env_root: b.env_root.clone(),
                    },
                )
            })
            .collect();
        let router = sessions.clone();
        let gateway_for: Arc<dyn Fn(&str) -> uwuwu_usecase::Gateway + Send + Sync> =
            Arc::new(move |project: &str| router.project(project));
        Arc::new(uwuwu_usecase::branch_probe::GatewayBranchProbe::new(
            probe_boards,
            gateway_for,
            spawn_models.for_default(),
            clock.clone(),
            uwuwu_usecase::branch_probe::PROBE_DEADLINE_MS,
        ))
    };
    if let Some(pg) = &pg_hub {
        pg.set_delivery_probe(delivery_probe.clone());
    }
    // Писатель один (тот же экземпляр у тулов и у watcher #2492):
    // поднят до TickUseCase — проходу нужен TaskWriter.
    let boards_cfg: Vec<(String, String)> = plan
        .boards
        .iter()
        .map(|b| (b.project.clone(), b.board.clone()))
        .collect();
    let task_writer = Arc::new(uwuwu_usecase::TaskWriteUseCase {
        board: board.clone(),
        fields: field_store,
        boards: boards_cfg.clone(),
        clock: clock.clone(),
        state: state.clone(),
    });
    let usecase = Arc::new(TickUseCase {
        board: board.clone(),
        sessions: sessions.clone(),
        prs: prs.clone(),
        clock: clock.clone(),
        state: state.clone(),
        models: spawn_models.clone(),
        boot_ms: clock.now_ms(),
        peak_continued_sessions: Default::default(),
        quota,
        master_ci: Some(Arc::new(gh_gateway) as Arc<dyn uwuwu_usecase::MasterCiProbe>),
        writer: Some(task_writer.clone() as Arc<dyn uwuwu_usecase::TaskWriter>),
        rate_limit_streaks: Default::default(),
        rate_limit_fallbacks: Default::default(),
        turn_returns: Default::default(),
    });

    let mode_label: &'static str = match plan.mode {
        uwuwu_usecase::Mode::Observe => "observe",
        uwuwu_usecase::Mode::Live => "live",
    };
    let task_view = Arc::new(uwuwu_usecase::TaskView::new(
        board.clone(),
        boards_cfg.clone(),
        String::new(),
    ));
    // Реестр целей: PG goals-таблица; memory-стенд отвечает «не заведены»
    // (GoalsRepo мок-реализация).
    let goals_repo: Arc<dyn uwuwu_usecase::GoalsRepo> = match &memory_hub {
        Some(mem) => mem.clone(),
        None => pg_hub.clone().expect("pg-хаб собран вне memory-режима"),
    };
    let goals_view = Arc::new(uwuwu_usecase::GoalsView::new(
        goals_repo,
        boards_cfg.iter().map(|(p, _)| p.clone()).collect(),
        String::new(),
    ));
    // PostgreSQL вики и поиска (uwuwu#2216): пул и миграции до адаптеров,
    // одноразовый импорт на буте по метке db_meta (флаг env только до
    // переключения). Вне memory-драйвера DATABASE_URL обязателен (secrets).
    let wiki_pool: Option<deadpool_postgres::Pool> = match memory_hub {
        Some(_) => None,
        None => Some(pg_pool.clone().expect("pg pool собран выше")),
    };
    let wiki: Arc<dyn uwuwu_usecase::WikiRepo> = match &memory_hub {
        Some(mem) => mem.clone(),
        None => Arc::new(wiki::PostgresWiki::new(
            wiki_pool.clone().expect("pool собран вне memory-режима"),
        )),
    };
    // Семантика: PostgreSQL/pgvector + локальная Ollama через релей (#1687, #2216).
    // Включение — наличием UWUWU_EMBED_URL; без неё поиск честно без индекса.
    // Отказ открытия (размерность/доступность PG) — громкий отказ старта.
    let embed_url = std::env::var("UWUWU_EMBED_URL")
        .ok()
        .filter(|v| !v.is_empty());
    let semantic_backend: Option<Arc<dyn uwuwu_usecase::SemanticBackend>> = match embed_url {
        Some(url) => {
            let embed: Arc<dyn search::Embedder> =
                Arc::new(search::OllamaEmbeddings::new(url, search::embed_model()));
            // PG-хаб индексирует и задачи (юзер-стори «по вики/задачам»)
            let issues: Option<Arc<dyn uwuwu_usecase::IssueIndexSource>> = pg_hub
                .clone()
                .map(|pg| pg as Arc<dyn uwuwu_usecase::IssueIndexSource>);
            let pool = wiki_pool
                .clone()
                .ok_or_else(|| "semantic: PostgreSQL-пул недоступен в memory-режиме".to_string())?;
            let backend = search::PgSemanticBackend::open(pool, wiki.clone(), issues, embed)
                .await
                .map_err(|e| e.to_string())?;
            Some(Arc::new(backend) as Arc<dyn uwuwu_usecase::SemanticBackend>)
        }
        None => None,
    };
    let search_usecase = Arc::new(uwuwu_usecase::SearchUseCase {
        semantic: semantic_backend.clone(),
    });

    // Blob-канал (#1292): сборка из env — см. build_blob_usecase.
    let blobs_usecase = build_blob_usecase(&cfg.blob)?;

    // Нативные вложения (#2374): тот же S3-носитель, метаданные — PG-доска.
    // Нет бакета или доски — missing-вариант с громким перечнем (ADR-010).
    let attachments_store = blobs_usecase.store_arc();
    let attachments_ready = attachments_store.is_some() && pg_hub.is_some();
    let attachments_usecase: Arc<uwuwu_usecase::AttachmentUseCase> =
        match (&attachments_store, &pg_hub) {
            (Some(store), Some(pg)) => Arc::new(uwuwu_usecase::AttachmentUseCase::ready(
                store.clone(),
                pg.clone(),
                blobs_usecase.limits(),
                cfg.blob.public_base_url.clone(),
            )),
            _ => {
                let missing: Vec<String> = s3::S3_ENV_NAMES
                    .iter()
                    .filter(|name| config::non_empty_env(name).is_none())
                    .map(|name| (*name).to_string())
                    .collect();
                Arc::new(uwuwu_usecase::AttachmentUseCase::missing(
                    missing,
                    blobs_usecase.limits(),
                    cfg.blob.public_base_url.clone(),
                ))
            }
        };

    // Хранилище секретов (#1892): redb рядом со state.json — см. build_secrets_usecase.
    let upload = blobs_usecase
        .store_arc()
        .map(|s| (s, blobs_usecase.limits()));
    let secrets_usecase = build_secrets_usecase(&cfg, &config_path, upload);

    // Писатель один: комментарий вопроса/ответа публикуется тем же
    // write-путём, что и обычный коммент (#2007); собран выше у TickUseCase.
    let questions = Arc::new(uwuwu_usecase::QuestionsUseCase {
        board: board.clone(),
        boards: boards_cfg.clone(),
        sessions: sessions.clone(),
        state: state.clone(),
        clock: clock.clone(),
        writer: task_writer.clone(),
    });

    let (tool_hub, writer_for_ui, crons_usecase) = build_tool_hub(ToolHubParts {
        task_writer,
        blobs_usecase: blobs_usecase.clone(),
        attachments_usecase: attachments_usecase.clone(),
        secrets_usecase: secrets_usecase.clone(),
        task_view,
        goals_view,
        wiki: wiki.clone(),
        questions,
        clock: clock.clone(),
        sessions: sessions.clone(),
        search_usecase: search_usecase.clone(),
        spawn_models: spawn_models.clone(),
        projects_checkout: plan
            .boards
            .iter()
            .map(|b| (b.project.clone(), b.checkout.clone()))
            .collect(),
        prs: prs_cached.clone(),
        project_repos: plan
            .boards
            .iter()
            .filter(|b| !b.repo.is_empty())
            .map(|b| (b.project.clone(), b.repo.clone()))
            .collect(),
        cup: plan.policy.cup,
        state: state.clone() as Arc<dyn uwuwu_usecase::CronStateStore>,
    });

    let ui_state: Option<Arc<api::ui::UiState>> = pg_hub.as_ref().map(|pg| {
        Arc::new(api::ui::UiState {
            pg: pg.clone(),
            writer: writer_for_ui.clone(),
            sessions: sessions.clone(),
            wiki: wiki.clone(),
            crons: crons_usecase.clone(),
            attachments: attachments_usecase.clone(),
            blobs: blobs_usecase.clone(),
            secrets: secrets_usecase.clone(),
            boards: boards_cfg.clone(),
        })
    });
    // OAuth 2.1 для MCP-клиентов (#1814): единственный гейт /mcp
    // (#2318). Секция [oauth] отсутствует — None: /mcp fail-closed 401.
    // Секция без env не доезжает сюда: secrets() отказал на старте.
    // Сборка OAuth-контура — до AppState (#2375): сервер целиком
    // кладётся полем `oauth` для обработчиков управления.
    let mut mcp_oauth = None;
    let mut oauth_server = None;
    let mut oauth_routes_opt = None;
    if let (Some(oauth_cfg), Some(password)) = (&cfg.oauth, &secrets.oauth_login_password) {
        let (oauth_routes, gate, server) = api::build_oauth(
            oauth_cfg,
            password,
            clock.clone(),
            &cfg.state_path(&config_path),
        )
        .await?;
        oauth_routes_opt = Some(oauth_routes);
        mcp_oauth = Some(gate);
        oauth_server = Some(server);
    }
    let http_state = Arc::new(api::AppState {
        mode: mode_label,
        wiki_db: wiki_pool.clone(),
        gate_cookie: secrets.opencode_gate_cookie.clone().map(Arc::new),
        login_password: secrets.opencode_password.clone().map(Arc::new),
        web_login_limiter: Arc::new(api::oauth::IpLimiter::new(
            cfg.api.web_login_limit,
            cfg.api.web_login_window_min.saturating_mul(60_000),
            clock.clone(),
        )),
        ui: ui_state,
        attachments: attachments_ready.then(|| attachments_usecase.clone()),
        oauth: oauth_server,
    });
    let mut app = api::http_router(http_state);
    if let Some(oauth_routes) = oauth_routes_opt {
        app = app.merge(oauth_routes);
    }
    let mcp_state = Arc::new(api::McpState {
        tools: tool_hub,
        oauth: mcp_oauth,
    });
    let app = app.merge(api::mcp_router(mcp_state));

    // Сателлиты конвейера: кроны (вики-носитель), триаж черновиков, дример
    let boards_info: Vec<(String, String, String)> = plan
        .boards
        .iter()
        .map(|b| (b.project.clone(), b.board.clone(), b.checkout.clone()))
        .collect();
    let sidecars = build_sidecars(SidecarDeps {
        boards_info,
        wiki: wiki.clone(),
        sessions: sessions.clone(),
        clock: clock.clone(),
        spawn_models: spawn_models.clone(),
        plan: plan.clone(),
        state: state.clone(),
        board: board.clone(),
        usecase: usecase.clone(),
        semantic_backend: semantic_backend.clone(),
        env_gc_hours: cfg.env_gc_hours,
        env_gc_observe: cfg.env_gc_observe,
        pipeline: cfg.pipeline.clone(),
        compact: cfg.compact.clone(),
    });

    // GC висячих/pending вложений (#2484): отдельный фоновый луп по
    // образцу env-gc — висячие не трогает ни один живой путь.
    // attachment_gc_ttl_secs = 0 — kill-switch: задача не заводится.
    if attachments_ready && cfg.blob.attachment_gc_ttl_secs > 0 {
        tokio::spawn(attachment_gc_loop(
            attachments_usecase.clone(),
            clock.clone(),
            uwuwu_usecase::runtime_values::poll_sec(),
        ));
        tracing::info!(
            event = "attachments.gc.enabled",
            ttl_secs = cfg.blob.attachment_gc_ttl_secs,
            "GC висячих/pending вложений включён"
        );
    }

    let http_task = tokio::spawn(serve(cfg.port(), app));
    // Boot-pass поверхности MCP (#2658): строго до первого тика
    // спавнов; бюджет и отложенные локации — в mcp_surface_boot_pass.
    mcp_surface_boot_pass(
        &sessions,
        &(state.clone() as Arc<dyn uwuwu_usecase::McpSurfaceStore>),
    )
    .await;
    let tick_task = tokio::spawn(tick_loop(TickLoopArgs {
        poll_sec: uwuwu_usecase::runtime_values::poll_sec(),
        plan,
        usecase,
        board: board.clone(),
        sidecars: Arc::new(sidecars),
        clock,
        wake,
    }));

    // Срез B' #1294: разводка «куча vs cgroup-учёт» — первая точка сразу
    // (бут), дальше по [pipeline] memory_snapshot_period_ms (page cache
    // прогревается чтением бинаря и файлов; Railway-метрика = cgroup current, куча = RSS).
    let memory_task = tokio::spawn(memory_loop());

    tokio::select! {
        _ = tokio::signal::ctrl_c() => {},
        _ = sigterm() => {},
    }
    tracing::info!(event = "server.stopping", "Server stopping");
    http_task.abort();
    tick_task.abort();
    memory_task.abort();
    Ok(())
}

/// Аргументы env-gc лупа (#1431) — не россыпь параметров
/// (qlty function-parameters).
struct EnvGcLoopArgs {
    usecase: Arc<TickUseCase>,
    boards: Vec<uwuwu_usecase::BoardPlan>,
    clock: Arc<dyn uwuwu_usecase::Clock>,
    hours: u32,
    observe: bool,
    poll_sec: u64,
    pipeline: config::PipelineCfg,
    /// Метки задачного дримера: снос env ждёт пост-обработку Done-строки.
    task_dreams: Arc<state::StateStore>,
}

/// env-gc (#1431): периодический снос env терминальных строк по доскам
/// конфига (пер-board механика клина холодного ящика: у каждой доски
/// свой чекаут/исполнитель/env_root). Интервал — poll_sec; длинный
/// проход не наслаивается — следующий начинается после сна.
async fn env_gc_loop(args: EnvGcLoopArgs) {
    let EnvGcLoopArgs {
        usecase,
        boards,
        clock,
        hours,
        observe,
        poll_sec,
        pipeline,
        task_dreams,
    } = args;
    let gone = uwuwu_usecase::env_gc::EnvGcGone::default();
    let residue = uwuwu_usecase::env_gc::EnvGcResidue::default();
    loop {
        for b in &boards {
            let tasks = match usecase.board.read_board(&b.board).await {
                Ok(t) => t,
                Err(e) => {
                    tracing::warn!(
                        event = "env.gc.board_failed",
                        board = %b.board,
                        error = %e,
                        "Доска не прочитана — доска пропущена до следующего прохода"
                    );
                    continue;
                }
            };
            let policy = uwuwu_usecase::env_gc::EnvGcPolicy {
                now_ms: clock.now_ms(),
                age_hours: hours,
                observe,
                batch_cap: pipeline.env_gc_batch_cap,
                deadline_ms: pipeline.env_gc_verdict_deadline_ms,
                delete_attempts: pipeline.env_gc_bootstrap_delete_attempts,
                script: pipeline.task_env_gc_script.clone(),
            };
            let sessions = usecase.sessions.project(&b.project);
            let ctx = uwuwu_usecase::env_gc::EnvGcCtx {
                board_name: &b.board,
                checkout: &b.checkout,
                env_root: &b.env_root,
                tasks: &tasks,
                sessions: &sessions,
                models: &usecase.models,
                board: usecase.board.as_ref(),
                task_dreams: task_dreams.as_ref(),
                gone: &gone,
                residue: &residue,
            };
            if let Err(e) = uwuwu_usecase::env_gc::sweep_envs(&ctx, policy).await {
                tracing::warn!(
                    event = "env.gc.failed",
                    board = %b.board,
                    error = %e,
                    "Проход env-gc упал — переедет следующим интервалом"
                );
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(poll_sec)).await;
    }
}

/// GC висячих/pending вложений (#2484): периодический проход
/// `gc_sweep` с интервалом poll_sec; длинный проход не наслаивается.
async fn attachment_gc_loop(
    attachments: Arc<uwuwu_usecase::AttachmentUseCase>,
    clock: Arc<dyn uwuwu_usecase::Clock>,
    poll_sec: u64,
) {
    loop {
        match attachments.gc_sweep(clock.now_ms() as i64).await {
            Ok(report) if report.removed > 0 || report.failed > 0 => {
                // failed без removed обязан быть виден операционке (#2484 ревью Low):
                // устойчиво падающий элемент иначе молчит каждый проход.
                if report.failed > 0 {
                    tracing::warn!(
                        event = "attachments.gc",
                        removed = report.removed,
                        bytes = report.bytes,
                        failed = report.failed,
                        "GC вложений: проход с failed-элементами"
                    );
                } else {
                    tracing::info!(
                        event = "attachments.gc",
                        removed = report.removed,
                        bytes = report.bytes,
                        failed = report.failed,
                        "GC вложений: проход убрал висячие/pending"
                    );
                }
            }
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(
                    event = "attachments.gc_failed",
                    error = %e,
                    "Проход GC вложений упал — переедет следующим интервалом"
                );
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(poll_sec)).await;
    }
}

/// Периодический снимок памяти (срез B' #1294): событие server.memory —
/// RSS процесса против cgroup-счётчика (Railway-метрика = cgroup current;
/// page cache от чтения бинаря/файлов, не куча).
async fn memory_loop() {
    let mut iv = tokio::time::interval(std::time::Duration::from_millis(
        uwuwu_usecase::runtime_values::memory_snapshot_period_ms(),
    ));
    iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        iv.tick().await;
        let m = diag::memory_snapshot();
        tracing::info!(
            event = "server.memory",
            rss_kb = m.rss_kb.map(|v| v.to_string()).as_deref().unwrap_or("n/a"),
            cgroup_current_kb = m
                .cgroup_current_kb
                .map(|v| v.to_string())
                .as_deref()
                .unwrap_or("n/a"),
            page_cache_kb = m
                .cgroup_file_kb
                .map(|v| v.to_string())
                .as_deref()
                .unwrap_or("n/a"),
            cgroup_anon_kb = m
                .cgroup_anon_kb
                .map(|v| v.to_string())
                .as_deref()
                .unwrap_or("n/a"),
            "Memory snapshot"
        );
    }
}

/// SIGTERM (Railway stop): graceful без паники.
async fn sigterm() {
    #[cfg(unix)]
    {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(e) => {
                tracing::warn!(event = "sigterm.setup_failed", error = %e, "Failed to listen SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    }
    #[cfg(not(unix))]
    std::future::pending::<()>().await;
}

async fn serve(port: u16, app: axum::Router) {
    let listener = match tokio::net::TcpListener::bind(("0.0.0.0", port)).await {
        Ok(l) => l,
        Err(e) => {
            tracing::error!(event = "http.bind_failed", port, error = %e, "Failed to bind http port");
            std::process::exit(1);
        }
    };
    tracing::info!(event = "http.listening", port, "Http listening");
    // ConnectInfo — честный peer для per-IP лимитеров OAuth (#1814);
    // за Railway peer — сам прокси, ключом служит X-Real-IP.
    let service = app.into_make_service_with_connect_info::<std::net::SocketAddr>();
    if let Err(e) = axum::serve(listener, service).await {
        tracing::error!(event = "http.failed", error = %e, "Http server failed");
    }
}

/// Сателлит тика: имя + замыкание-проход (мягкая изоляция отказов).
fn sidecar_timeout() -> Duration {
    Duration::from_millis(uwuwu_usecase::runtime_values::sidecar_timeout_ms())
}

struct Sidecar {
    name: String,
    /// `None` — тик длится столько, сколько нужно (semantic-sync).
    timeout: Option<Duration>,
    #[allow(clippy::type_complexity)]
    tick: Box<
        dyn Fn() -> std::pin::Pin<
                Box<
                    dyn std::future::Future<Output = Result<(), uwuwu_usecase::UsecaseError>>
                        + Send,
                >,
            > + Send
            + Sync,
    >,
}

async fn sidecar_ticks(sidecars: &[Sidecar]) -> Result<(), uwuwu_usecase::UsecaseError> {
    for s in sidecars {
        // Таймаут — политика сайдкара, а не глобальный предохранитель.
        // semantic-sync индексирует до завершения: обрыв по времени (#1730)
        // не давал дойти до события semantic.index_state и stagnировал индекс.
        let result = match s.timeout {
            Some(limit) => match tokio::time::timeout(limit, (s.tick)()).await {
                Ok(result) => result,
                Err(_) => {
                    tracing::error!(
                        event = "sidecar.timeout", sidecar = %s.name,
                        "Sidecar tick exceeded its timeout — skipped, queue alive");
                    continue;
                }
            },
            None => (s.tick)().await,
        };
        if let Err(e) = result {
            tracing::error!(
                event = "sidecar.tick_failed", sidecar = %s.name, error = %e, "Sidecar failed");
        }
    }
    Ok(())
}

/// Аргументы тик-лупа: группировка (qlty function-parameters #1281).
struct TickLoopArgs {
    poll_sec: u64,
    plan: Arc<uwuwu_usecase::TickPlan>,
    usecase: Arc<TickUseCase>,
    /// Коммент на строку при потере работы (#1980): один на эпизод.
    board: Arc<dyn TaskBoardRepo>,
    sidecars: Arc<Vec<Sidecar>>,
    clock: Arc<dyn uwuwu_usecase::Clock>,
    /// Wakeup мутаций доски (#2348): ожидание вместо сна; сайдкары —
    /// только на таймерном исходе (NFT-1 плана #1531).
    wake: board::wakeup::TickWakeup,
}

/// Один инцидент-сигнал (#1281): регистрирует эскалацию в скользящем окне;
/// при превышении порога и истёкшем cooldown — один ТГ-сигнал владельцу
/// (сигнал только в лог после сноса [notify], #2349).
async fn incident_signal(loudness: &mut IncidentLoudness, now_ms: u64) {
    if !loudness.register(now_ms) {
        return;
    }
    let text = format!(
        "⚠︎ uwuwu: инцидент сталл-детекта — {} эскалаций за скользящее окно \
         ({} мин): массовая парковка stage-сессий в Needs attention. \
         Разбор — на доске.",
        loudness.escalations_in_window(),
        uwuwu_usecase::runtime_values::incident_window_ms() / 60_000,
    );
    tracing::warn!(
        event = "stall.incident_unnotified",
        escalations = loudness.escalations_in_window(),
        text = %text,
        "Инцидент сталл-детекта: сигнал только в лог после сноса [notify] (#2349)"
    );
}

/// Сигнал лимитного окна (#1477): паузы — не инцидент сбоя, а норма
/// контура; владельцу нужен факт начала окна — один ТГ на окно
/// (порог и кулдаун из [pipeline]). Сигнал только в лог (#2349).
async fn limit_pause_signal(loudness: &mut IncidentLoudness, now_ms: u64, rows_paused: usize) {
    if !loudness.register(now_ms) {
        return;
    }
    let text = format!(
        "⏳ uwuwu: лимит квоты провайдера моделей — {rows_paused} строк на лимитной \
         паузе (сталл-детект держит без эскалаций, конвейер продолжит сам \
         после спада процента). Разбор — не нужен."
    );
    tracing::warn!(
        event = "quota.limit_unnotified",
        rows = rows_paused,
        text = %text,
        "Лимитное окно: сигнал только в лог после сноса [notify] (#2349)"
    );
}

/// Транспортная деградация executor'а (#1312): отказы union-скана за
/// скользящее окно — один ТГ-сигнал владельцу per-executor через тот же
/// инцидент-контур #1281. Сигнал только в лог (#2349).
async fn executor_unavailable_signal(
    incidents: &mut ExecutorLoudness,
    executor: &str,
    now_ms: u64,
) {
    let Some(incident) = incidents.register_failure(executor, now_ms) else {
        return;
    };
    let text = format!(
        "⚠︎ uwuwu: executor «{}» недоступен — {} транспортных отказов за {} мин: \
         дример/CUP деградированы, спавны в hold. Лечение: рестарт rathole-клиента на ноде.",
        incident.executor,
        incident.failures_in_window,
        uwuwu_usecase::runtime_values::executor_unavailable_window_ms() / 60_000,
    );
    tracing::warn!(
        event = "executor.unavailable_unnotified",
        executor = %incident.executor,
        failures = incident.failures_in_window,
        text = %text,
        "Executor недоступен: сигнал только в лог после сноса [notify] (#2349)"
    );
}

/// Потеря работы конвейера (#1980): транспортный отказ действия, который
/// дошёл до `action.failed`. Один сигнал на эпизод — только в лог (#2349).
async fn transport_loss_signal(
    loudness: &mut IncidentLoudness,
    now_ms: u64,
    losses: usize,
    rows: &[u64],
) -> bool {
    if !loudness.register(now_ms) {
        return false;
    }
    let text = format!(
        "⚠︎ uwuwu: потеря работы — {losses} транспортных отказов исполнителя \
         в этом тике (строки {rows:?}). Действие конвейера не выполнено; разбор — \
         в логе `action.failed` и `executor.transport_failed`.",
    );
    tracing::warn!(
        event = "loss.unnotified",
        source = "action",
        count = losses,
        numbers = ?rows,
        losses_in_window = loudness.escalations_in_window(),
        text = %text,
        "Потеря работы: сигнал только в лог после сноса [notify] (#2349)"
    );
    true
}

/// Видимость потери на самой строке (#1980): один коммент на строку на
/// эпизод. Тик-коммент для wake-пути чужой — на следующем тике строка получит
/// ход; текст явно снимает требование действия от агента.
async fn post_transport_loss_comments(
    board: &Arc<dyn TaskBoardRepo>,
    rows: &[u64],
    commented: &mut std::collections::HashSet<u64>,
) {
    for number in rows {
        if !commented.insert(*number) {
            continue;
        }
        let body = "⚠︎ Transport failure: an executor action failed before the HTTP \
                    response; the work item may not have been performed. Information only — \
                    no agent action is required (positional control read is in the log).";
        if let Err(e) = board.post_comment(*number, body).await {
            tracing::error!(
                event = "loss.comment_failed",
                number = *number,
                error = %e,
                "Коммент о потере работы не опубликован"
            );
        }
    }
}

/// Давка CUP (#1412): серия гашений low/empty-жертв за скользящее окно —
/// один ТГ-сигнал владельцу через тот же инцидент-контур #1281. Гашение
/// перестало быть «смертью» для луп-гварда (#1412), серия гашений —
/// сигнал ёмкости: очереди кандидатов гасят волной. Только в лог (#2349).
async fn preempt_pressure_signal(loudness: &mut IncidentLoudness, now_ms: u64) {
    if !loudness.register(now_ms) {
        return;
    }
    let text = format!(
        "⚠︎ uwuwu: давка CUP — {} гашений low/empty-активов за {} мин: \
         очереди кандидатов гасят волной, строки возвращаются в очередь. \
         Проверить ёмкость капа и приоритеты строк.",
        loudness.escalations_in_window(),
        uwuwu_usecase::runtime_values::incident_window_ms() / 60_000,
    );
    tracing::warn!(
        event = "cup.preempt_unnotified",
        escalations = loudness.escalations_in_window(),
        text = %text,
        "Давка CUP: сигнал только в лог после сноса [notify] (#2349)"
    );
}

async fn tick_loop(args: TickLoopArgs) {
    let TickLoopArgs {
        poll_sec,
        plan,
        usecase,
        board,
        sidecars,
        clock,
        wake,
    } = args;
    // Инцидент-громкость (#1281): N+ сталл-эскалаций за скользящее окно —
    // один ТГ-сигнал владельцу вместо N тихих парковок. Окно неперсистентно
    // осознанно: волна эскалаций, разнесённая через рестарт, одного сигнала
    // не даст — «рестарт = свежее окно» (философия ADR-107), персистентность
    // планом не требовалась.
    let mut loudness = IncidentLoudness::new(
        uwuwu_usecase::runtime_values::incident_threshold(),
        uwuwu_usecase::runtime_values::incident_window_ms(),
        uwuwu_usecase::runtime_values::incident_cooldown_ms(),
    );
    // Громкость деградации executor'ов (#1312): per-executor инциденты —
    // те же параметры окна, что у сталла; окно неперсистентно осознанно
    // («рестарт = свежее окно», философия ADR-107).
    let mut executor_incidents = ExecutorLoudness::new(
        uwuwu_usecase::runtime_values::executor_unavailable_threshold(),
        uwuwu_usecase::runtime_values::executor_unavailable_window_ms(),
        uwuwu_usecase::runtime_values::executor_unavailable_cooldown_ms(),
    );
    // Громкость давки CUP (#1412): глобальная размерность (давка — явление
    // всех исполнителей сразу, per-executor не подходит) — отдельный
    // инстанс того же IncidentLoudness; окно неперсистентно — философия
    // ADR-107.
    let mut preempt_loudness = IncidentLoudness::new(
        uwuwu_usecase::runtime_values::incident_threshold(),
        uwuwu_usecase::runtime_values::incident_window_ms(),
        uwuwu_usecase::runtime_values::incident_cooldown_ms(),
    );
    // Громкость лимитного окна (#1477): threshold 1 + cooldown ≥ окна —
    // один сигнал на окно исчерпания подписки; окно неперсистентно —
    // философия ADR-107.
    let mut limit_loudness = IncidentLoudness::new(
        uwuwu_usecase::runtime_values::limit_signal_threshold(),
        uwuwu_usecase::runtime_values::incident_window_ms(),
        uwuwu_usecase::runtime_values::limit_signal_cooldown_ms(),
    );
    // Потери работы (#1980): порог 1 — каждый первый отказ эпизода громкий;
    // строки, уже прокомментированные в эпизоде, хранятся здесь же.
    let mut loss_loudness = IncidentLoudness::new(
        LOSS_SIGNAL_THRESHOLD,
        uwuwu_usecase::runtime_values::incident_window_ms(),
        uwuwu_usecase::runtime_values::incident_cooldown_ms(),
    );
    let mut loss_commented: std::collections::HashSet<u64> = std::collections::HashSet::new();
    // Сайдкары по elapsed (#2609): раньше — только на Timeout ожидания,
    // и занятая фабрика (wakeup каждые секунды) голодала их бесконечно.
    // Окно неперсистентно: рестарт = первый круг сайдкаров не раньше
    // первого analys-сигнала или через poll_sec.
    let mut last_sidecar_run = std::time::Instant::now();
    loop {
        let started = std::time::Instant::now();
        // #2348: проход и пост-обработка outcome — под актором tick:
        // собственные мутации доски wakeup не ставят (см. board::wakeup).
        crate::board::scoped_actor("tick", async {
            match usecase.run(&plan).await {
                Ok(outcome) => {
                    for _ in 0..outcome.stall_flagged {
                        incident_signal(&mut loudness, clock.now_ms()).await;
                    }
                    for _ in 0..outcome.preempts {
                        preempt_pressure_signal(&mut preempt_loudness, clock.now_ms()).await;
                    }
                    for executor in &outcome.executors_failed {
                        executor_unavailable_signal(
                            &mut executor_incidents,
                            executor,
                            clock.now_ms(),
                        )
                        .await;
                    }
                    if outcome.limit_paused > 0 {
                        limit_pause_signal(
                            &mut limit_loudness,
                            clock.now_ms(),
                            outcome.limit_paused,
                        )
                        .await;
                    }
                    if outcome.transport_losses > 0 {
                        if transport_loss_signal(
                            &mut loss_loudness,
                            clock.now_ms(),
                            outcome.transport_losses,
                            &outcome.transport_loss_rows,
                        )
                        .await
                        {
                            // Новый эпизод — счёт комментариев начинается заново.
                            loss_commented.clear();
                        }
                        post_transport_loss_comments(
                            &board,
                            &outcome.transport_loss_rows,
                            &mut loss_commented,
                        )
                        .await;
                    }
                }
                Err(e) => {
                    // тик не роняет сервер: следующий проход через poll_sec
                    tracing::error!(
                        event = "tick.failed",
                        error = %e,
                        elapsed_ms = started.elapsed().as_millis() as u64,
                        "Tick failed"
                    );
                }
            }
        })
        .await;
        let waited = wake.wait(std::time::Duration::from_secs(poll_sec)).await;
        // Сайдкары (#2609): Timeout прежний триггер; analys-след — сразу
        // следующим проходом по записи в аналитику; elapsed ≥ poll_sec —
        // гарантия от голодания при любом трафике (только записи в
        // аналитику считаются для prompt-пути, чужой трафик окно не
        // сбрасывает, а лишь откладывает до границы elapsed).
        let sidecars_ran = waited == crate::board::wakeup::TickWait::Timeout
            || wake.take_analys_pending()
            || last_sidecar_run.elapsed() >= std::time::Duration::from_secs(poll_sec);
        if sidecars_ran {
            last_sidecar_run = std::time::Instant::now();
            if let Err(e) = sidecar_ticks(&sidecars).await {
                tracing::error!(event = "sidecar.failed", error = %e, "Sidecar tick failed");
            }
        }
        tracing::info!(
            event = "tick.wait",
            outcome = ?waited,
            sidecars_ran,
            "Tick wait finished"
        );
    }
}

#[cfg(test)]
#[path = "mcp_surface_boot_tests.rs"]
mod mcp_surface_boot_tests;

#[cfg(test)]
#[path = "mcp_surface_listing_tests.rs"]
mod mcp_surface_listing_tests;

#[cfg(test)]
mod spawn_cap_tests {
    use super::spawn_cap_from;

    #[test]
    fn env_overrides_snapshot_and_bad_value_falls_back() {
        assert_eq!(spawn_cap_from(Some("7".into()), 10), 7);
        assert_eq!(spawn_cap_from(Some(" 0 ".into()), 10), 0);
        assert_eq!(spawn_cap_from(Some("bad".into()), 10), 10);
        assert_eq!(spawn_cap_from(None, 10), 10);
    }
}
