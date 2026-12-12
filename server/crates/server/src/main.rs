//! uwuwu-server — внешний слой контура uwuwu (hub#1133):
//! реализации портов (gh-hub, опенкод, PR-шлюз, state, часы) +
//! presentation (HTTP; MCP) + композиция. Структура: api/ executor/
//! github/ search/ wiki/ + main/config/state/clock/mockhub.
//! Зависимости: server → usecase → domain, только внутрь.

mod api;
mod board;
mod clean_journal;
mod clock;
#[cfg(test)]
mod committed_configs_tests;
mod config;
mod db;
mod diag;
#[cfg(test)]
mod direct_tick_tests;
mod executor;
#[cfg(test)]
mod executor_signal_tests;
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
mod rename_journal;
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
mod tg;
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
    let mut cfg = Config::load(&config_path)?;
    // env-оверрайды прод-окружения (Railway): executor через внутренний
    // rathole-релей (relay.railway.internal:2335) — без публичного домена,
    // Caddy-прокси и внешних куки (снимает класс «гейт недоступен»).
    if let Ok(url) = std::env::var("UWUWU_EXECUTOR_URL") {
        if !url.is_empty() {
            cfg.executor.url = url;
        }
    }
    let secrets = cfg.secrets()?;
    // Одноразовый режим wiki-import (uwuwu#2216, S4/S5): миграции и импорт
    // архива хаба в БД из DATABASE_URL, затем выход. Репетиция переключения
    // и тесты импорта; полный сервер не поднимается.
    if std::env::args().any(|a| a == "wiki-import") {
        let pool =
            db::open_pool(&secrets.database_url).map_err(|e| BootError::Runtime(e.to_string()))?;
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(|e| BootError::Runtime(e.to_string()))?;
        return rt
            .block_on(async {
                db::migrations::migrate(&secrets.database_url).await?;
                wiki::bootstrap::ensure_imported(
                    &pool,
                    &cfg.hub.repo,
                    "main",
                    &secrets.gh_token,
                    true,
                )
                .await
            })
            .map_err(|e| BootError::Runtime(e.to_string()));
    }
    let plan = Arc::new(cfg.to_tick_plan().map_err(BootError::Runtime)?);
    tracing::info!(
        event = "server.started",
        mode = ?cfg.mode(),
        executor = %cfg.executor.name,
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

/// Композиция исполнителей и роутера «проект → executor» (#1203):
/// дефолтный [executor]/UWUWU_EXECUTOR_URL + клиенты именованных
/// [[executors]]; basic-пароль и гейт-кука общие (именованный исполнитель использует тот же
/// UWUWU_OPENCODE_PASSWORD). Спавн-бюджет — один на все per-project
/// хэндлы; UWUWU_SPAWNS_MAX_PER_HOUR=0 — kill-switch (деф. 10).
fn build_sessions(
    cfg: &Config,
    secrets: &config::Secrets,
    clock: Arc<dyn uwuwu_usecase::Clock>,
) -> Result<Arc<uwuwu_usecase::SessionRouter>, String> {
    let raw_default: Arc<dyn uwuwu_usecase::AgentSessionGateway> =
        Arc::new(executor::OpencodeClient::new(
            cfg.executor.url.clone(),
            secrets.opencode_password.clone().unwrap_or_default(),
            secrets.opencode_gate_cookie.clone(),
        ));
    let spawn_cap = spawn_cap_from(
        std::env::var("UWUWU_SPAWNS_MAX_PER_HOUR").ok(),
        uwuwu_usecase::runtime_values::spawns_max_per_hour(),
    );
    let shared_budget = Arc::new(std::sync::Mutex::new(uwuwu_domain::SpawnBudget::new(
        spawn_cap,
        uwuwu_usecase::runtime_values::spawn_budget_window_ms(),
    )));
    let budgeted_default: Arc<dyn uwuwu_usecase::AgentSessionGateway> =
        Arc::new(executor::BudgetedSessions::with_shared(
            raw_default.clone(),
            shared_budget.clone(),
            clock.clone(),
        ));
    let mut named_gateways: HashMap<String, Arc<dyn uwuwu_usecase::AgentSessionGateway>> =
        HashMap::new();
    for e in &cfg.executors {
        let raw: Arc<dyn uwuwu_usecase::AgentSessionGateway> =
            Arc::new(executor::OpencodeClient::new(
                e.url.clone(),
                secrets.opencode_password.clone().unwrap_or_default(),
                secrets.opencode_gate_cookie.clone(),
            ));
        named_gateways.insert(
            e.name.clone(),
            Arc::new(executor::BudgetedSessions::with_shared(
                raw,
                shared_budget.clone(),
                clock.clone(),
            )),
        );
    }
    let mut by_project: HashMap<String, Arc<dyn uwuwu_usecase::AgentSessionGateway>> =
        HashMap::new();
    for p in &cfg.project {
        // именованный маршрут — только явная ссылка на НЕ дефолтного
        // исполнителя (None/дефолт/пусто → бюджетный дефолт-хэндл)
        let handle = match p.executor.as_deref().map(str::trim) {
            Some(target) if !target.is_empty() && target != cfg.executor.name => {
                let gateway = named_gateways.get(target).ok_or_else(|| {
                    format!(
                        "конфиг: проект «{}»: executor «{}» не собран (валидация пропустила?)",
                        p.name, target
                    )
                })?;
                gateway.clone()
            }
            _ => budgeted_default.clone(),
        };
        by_project.insert(p.name.trim().to_string(), handle);
    }
    let named: Vec<(String, Arc<dyn uwuwu_usecase::AgentSessionGateway>)> = cfg
        .executors
        .iter()
        .map(|e| match named_gateways.get(&e.name) {
            Some(gateway) => Ok((e.name.clone(), gateway.clone())),
            None => Err(format!(
                "конфиг: executor «{}» не собран (валидация пропустила?)",
                e.name
            )),
        })
        .collect::<Result<Vec<_>, String>>()?;
    let router = Arc::new(uwuwu_usecase::SessionRouter::new(
        &cfg.executor.name,
        budgeted_default,
        named,
        by_project,
    ));
    Ok(router)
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
    };
    let store = s3::TigrisBlobStore::new(config)?;
    Ok(Arc::new(uwuwu_usecase::BlobUseCase::ready(
        Arc::new(store),
        uwuwu_usecase::BlobLimits {
            max_bytes: blob.max_bytes,
            presign_ttl_secs: blob.presign_ttl_secs,
            presign_put_ttl_secs: blob.presign_put_ttl_secs,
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
            Arc::new(uwuwu_usecase::SecretsUseCase::ready(
                Arc::new(store),
                projects,
            ))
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

/// Одноразовый импорт хаба (#1531 С8): UWUWU_IMPORT_HUB=1 — импорт и выход.
/// Вынесено из run() под гейт размеров (ревью раунд 2, Common-2).
async fn run_import_if_requested(
    cfg: &Config,
    secrets: &config::Secrets,
    plan: &uwuwu_usecase::TickPlan,
) -> Result<bool, String> {
    // Одноразовый импорт хаба (#1531 С8): UWUWU_IMPORT_HUB=1 — импорт и выход.
    if std::env::var("UWUWU_IMPORT_HUB").is_ok_and(|v| v == "1") {
        let delta = std::env::var("UWUWU_IMPORT_DELTA").is_ok_and(|v| v == "1");
        let boards: Vec<(String, String)> = plan
            .boards
            .iter()
            .map(|b| (b.project.clone(), b.board.clone()))
            .collect();
        let source_hub = github::GitHubHub::new(cfg.hub.repo.clone(), secrets.gh_token.clone());
        let report = board::import::import_hub(
            &secrets.database_url,
            &cfg.hub.repo,
            &secrets.gh_token,
            &boards,
            delta,
            &source_hub,
        )
        .await
        .map_err(|e| e.to_string())?;
        tracing::info!(
            event = "hub.import.done",
            tasks = report.tasks,
            comments = report.comments,
            sessions = report.sessions,
            goals = report.goals,
            delta,
            "Импорт хаба в PostgreSQL завершён"
        );
        println!(
            "import done: tasks={} comments={} sessions={} goals={} delta={}",
            report.tasks, report.comments, report.sessions, report.goals, delta
        );
        return Ok(true);
    }
    Ok(false)
}

/// Проводка носителя задач: memory | postgres | github хабы и пул.
struct BoardWiring {
    board: Arc<dyn uwuwu_usecase::TaskBoardRepo>,
    field_store: Arc<dyn uwuwu_usecase::IssueFieldStore>,
    memory_hub: Option<Arc<mockhub::MemoryHub>>,
    github_hub: Option<Arc<github::GitHubHub>>,
    pg_hub: Option<Arc<board::PostgresBoard>>,
    pg_pool: Option<deadpool_postgres::Pool>,
}

/// Сборка доски и пула PostgreSQL (вынесено из run(), гейт размеров).
async fn build_board_wiring(
    cfg: &Config,
    secrets: &config::Secrets,
    plan: &uwuwu_usecase::TickPlan,
) -> Result<BoardWiring, String> {
    let use_memory_hub = cfg.hub.driver == "memory";
    let memory_hub: Option<Arc<mockhub::MemoryHub>> = if use_memory_hub {
        Some(Arc::new(mockhub::MemoryHub::from_env()))
    } else {
        None
    };
    let mut github_hub: Option<Arc<github::GitHubHub>> = None;
    let use_pg_hub = cfg.hub.driver == "postgres";
    // Пул PostgreSQL для драйверов postgres/github собирается до доски:
    // postgres-доска (#1531) и вики делят один инстанс и пул.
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
        None if use_pg_hub => {
            let pool = pg_pool.clone().expect("pg pool собран вне memory-режима");
            let boards_cfg: Vec<(String, String)> = plan
                .boards
                .iter()
                .map(|b| (b.project.clone(), b.board.clone()))
                .collect();
            let pg = Arc::new(board::PostgresBoard::new(pool, boards_cfg));
            pg_hub = Some(pg.clone());
            tracing::info!(event = "hub.postgres", "Хаб: postgres (#1531)");
            (
                pg.clone() as Arc<dyn uwuwu_usecase::TaskBoardRepo>,
                pg as Arc<dyn uwuwu_usecase::IssueFieldStore>,
            )
        }
        None => {
            let gh = Arc::new(github::GitHubHub::new(
                cfg.hub.repo.clone(),
                secrets.gh_token.clone(),
            ));
            github_hub = Some(gh.clone());
            (
                gh.clone() as Arc<dyn uwuwu_usecase::TaskBoardRepo>,
                gh.fields() as Arc<dyn uwuwu_usecase::IssueFieldStore>,
            )
        }
    };
    Ok(BoardWiring {
        board,
        field_store,
        memory_hub,
        github_hub,
        pg_hub,
        pg_pool,
    })
}

struct ToolHubParts {
    task_writer: Arc<uwuwu_usecase::TaskWriteUseCase>,
    blobs_usecase: Arc<uwuwu_usecase::BlobUseCase>,
    secrets_usecase: Arc<uwuwu_usecase::SecretsUseCase>,
    task_view: Arc<uwuwu_usecase::TaskView>,
    goals_view: Arc<uwuwu_usecase::GoalsView>,
    wiki: Arc<dyn uwuwu_usecase::WikiRepo>,
    questions: Arc<uwuwu_usecase::QuestionsUseCase>,
    boards_cfg: Vec<(String, String)>,
    clock: Arc<dyn uwuwu_usecase::Clock>,
    sessions: Arc<uwuwu_usecase::SessionRouter>,
    search_usecase: Arc<uwuwu_usecase::SearchUseCase>,
    clean_journals: Arc<clean_journal::JsonCleanJournals>,
    rename_preimages: Arc<rename_journal::JsonStatusPreImages>,
    memory_hub: Option<Arc<mockhub::MemoryHub>>,
    pg_hub: Option<Arc<board::PostgresBoard>>,
    github_hub: Option<Arc<github::GitHubHub>>,
    spawn_models: Arc<uwuwu_usecase::SpawnModels>,
    projects_checkout: std::collections::HashMap<String, String>,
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
        secrets_usecase,
        task_view,
        goals_view,
        wiki,
        questions,
        boards_cfg,
        clock,
        sessions,
        search_usecase,
        clean_journals,
        rename_preimages,
        memory_hub,
        pg_hub,
        github_hub,
        spawn_models,
        projects_checkout,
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
        None,
    ));
    let tool_hub = Arc::new(api::ToolHub {
        blobs: blobs_usecase,
        secrets: secrets_usecase,
        tasks: task_view,
        goals: goals_view,
        docs: Arc::new(uwuwu_usecase::DocsView::new(wiki.clone())),
        grep: Arc::new(uwuwu_usecase::DocsGrepUseCase { wiki: wiki.clone() }),
        person: Arc::new(uwuwu_usecase::PersonView::new(wiki.clone())),
        writer: task_writer,
        questions,
        clean: Arc::new(uwuwu_usecase::TaskCleanUseCase {
            // driver-независимо: gh-хаб и memory-хаб несут CleanBoardRepo
            clean: match &memory_hub {
                Some(mem) => mem.clone() as Arc<dyn uwuwu_usecase::CleanBoardRepo>,
                None => {
                    if let Some(pg) = &pg_hub {
                        pg.clone() as Arc<dyn uwuwu_usecase::CleanBoardRepo>
                    } else {
                        github_hub.clone().expect("gh-хаб собран при driver=github")
                            as Arc<dyn uwuwu_usecase::CleanBoardRepo>
                    }
                }
            },
            journals: clean_journals,
            boards: boards_cfg.clone(),
            clock: clock.clone(),
        }),
        status: Arc::new(uwuwu_usecase::BoardStatusRenameUseCase {
            // rename статуса канбана (#1447): driver-независимо, как clean
            repo: match &memory_hub {
                Some(mem) => mem.clone() as Arc<dyn uwuwu_usecase::BoardStatusRepo>,
                None => {
                    if let Some(pg) = &pg_hub {
                        pg.clone() as Arc<dyn uwuwu_usecase::BoardStatusRepo>
                    } else {
                        github_hub.clone().expect("gh-хаб собран при driver=github")
                            as Arc<dyn uwuwu_usecase::BoardStatusRepo>
                    }
                }
            },
            journal: rename_preimages,
            boards: boards_cfg.clone(),
            clock: clock.clone(),
        }),
        wiki: wiki.clone(),
        sessions: sessions.clone(),
        search: search_usecase.clone(),
        crons: crons_usecase.clone(),
    });
    (tool_hub, writer_for_ui, crons_usecase)
}

/// Сборка сайдкаров тика (вынесено из run() под гейт сложности, раунд 4).
/// Поля конфига, читаемые сборкой сайдкаров (вид cfg из run()).
struct SidecarCfgView {
    sweep_days: u32,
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
    notify: Option<(Arc<dyn uwuwu_usecase::TelegramGateway>, i64)>,
    board: Arc<dyn uwuwu_usecase::TaskBoardRepo>,
    usecase: Arc<uwuwu_usecase::TickUseCase>,
    semantic_backend: Option<Arc<dyn uwuwu_usecase::SemanticBackend>>,
    sweep_days: u32,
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
        notify,
        board,
        usecase,
        semantic_backend,
        sweep_days,
        env_gc_hours,
        env_gc_observe,
        pipeline,
        compact,
    } = deps;
    let cfg = SidecarCfgView {
        sweep_days,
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
        // учёт ранов — state-секция crons, сбои — ТГ через [notify] (#1480)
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
            notify.clone(),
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
    {
        // клин холодного ящика (#1293): терминальные строки старше
        // sweep_days суток уходят в архив Projects v2 — снапшот несёт
        // активный контур. sweep_days = 0 — kill-switch: sidecar вообще
        // не создаётся (дефолт serde 0 = выкл; боевой конфиг — 7).
        // Обратите внимание: observe-гейт здесь **внутренний**
        // (sweep_board логирует кандидатов и не мутирует), не общий
        // no-op `if is_observe { return }` — observe-фаза обязана
        // показывать кандидатов
        if cfg.sweep_days > 0 {
            let sweep_board_repo = board.clone();
            let sweep_boards = plan.boards.clone();
            let sweep_clock = clock.clone();
            sidecars.push(Sidecar {
                name: "sweeper".into(),
                timeout: Some(sidecar_timeout()),
                tick: Box::new(move || {
                    let board = sweep_board_repo.clone();
                    let boards = sweep_boards.clone();
                    let clock = sweep_clock.clone();
                    Box::pin(async move {
                        let now_ms = clock.now_ms();
                        // Дебаг-гейт одной строки (как у тика): UWUWU_ONLY_TASK
                        // — клин действует только по ней; живая проба против
                        // реального репо не запускает сотенную первую волну
                        let only = std::env::var("UWUWU_ONLY_TASK")
                            .ok()
                            .and_then(|v| v.trim().parse::<u64>().ok());
                        for b in &boards {
                            let mut tasks = board.read_board(&b.board).await?;
                            if let Some(n) = only {
                                tasks.retain(|t| t.number() == n);
                            }
                            uwuwu_usecase::sweeper::sweep_board(
                                board.as_ref(),
                                &b.board,
                                &tasks,
                                uwuwu_usecase::sweeper::SweepPolicy {
                                    now_ms,
                                    age_days: cfg.sweep_days,
                                    observe: is_observe,
                                    batch_cap: cfg.pipeline.sweep_batch_cap,
                                    budget_floor: cfg.pipeline.budget_floor,
                                },
                            )
                            .await?;
                        }
                        Ok(())
                    })
                }),
            });
        }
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

        // На локальной Ollama квотных 429 больше нет (#1687): любой отказ
        // синка (транспорт, таймаут, неверный ответ) — пауза [search] sync_backoff_ms,
        // чтобы не долбить лежащий релей каждые poll_sec.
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
    if run_import_if_requested(&cfg, &secrets, &plan).await? {
        return Ok(());
    }
    let wiring = build_board_wiring(&cfg, &secrets, &plan).await?;
    let board = wiring.board;
    let field_store = wiring.field_store;
    let memory_hub = wiring.memory_hub;
    let github_hub = wiring.github_hub;
    let pg_hub = wiring.pg_hub;
    let pg_pool = wiring.pg_pool;
    // Исполнители и роутер «проект → executor» (#1203)
    let clock = Arc::new(clock::SystemClock);
    let sessions = build_sessions(&cfg, &secrets, clock.clone())?;
    // PR-гейт: диспетчер по хосту PR-URL — GitHub + Gitea (#1269)
    let prs = Arc::new(prgate::RoutedPrGateway::new(
        github::GhPrGateway::new(secrets.gh_token.clone()),
        gitea::GiteaPrGateway::new(secrets.gitea_tokens.clone()),
    ));
    let state_path = cfg.state_path(&config_path);
    // Бэкенд состояния (#2347 С4): прод (database_url задан) — PostgreSQL
    // server_state с boot-миграцией файла; memory-стенды — прежний JSON.
    let state_store = if secrets.database_url.is_empty() {
        state::StateStore::load(state_path, clock.clone())
    } else {
        state::StateStore::load_pg(&secrets.database_url, state_path, clock.clone())
            .map_err(|e| format!("state pg load: {e}"))?
    };
    let state = Arc::new(state_store);
    // undo-журнал чистки (#1158): файл рядом со state.json на volume
    let clean_journals = Arc::new(clean_journal::JsonCleanJournals::load(
        cfg.state_path(&config_path).with_file_name("undo.json"),
    ));
    // write-ahead pre-image журнал rename статуса (#1447): рядом со state.json
    let rename_preimages = Arc::new(rename_journal::JsonStatusPreImages::load(
        cfg.state_path(&config_path)
            .with_file_name("rename-pre-image.json"),
    ));
    // Два слоя карты моделей (#1684): алиасы несут raw, агенты ссылаются
    // на алиас. Ошибка любого слоя — отказ старта, не тихий фоллбэк.
    let spawn_models = Arc::new(uwuwu_usecase::SpawnModels::from_config(
        &cfg.executor.model_aliases,
        &cfg.executor.models,
        &cfg.pipeline.peak_provider,
    )?);
    // Проба квоты подписки провайдера (#1477): opt-in владельца ([quota]).
    // Секция без ключа-env — громкий старт-отказ (прецедент [notify]:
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
    let usecase = Arc::new(TickUseCase {
        board: board.clone(),
        sessions: sessions.clone(),
        prs: prs.clone(),
        clock: clock.clone(),
        state: state.clone(),
        models: spawn_models.clone(),
        boot_ms: clock.now_ms(),
        quota,
    });

    let mode_label: &'static str = match plan.mode {
        uwuwu_usecase::Mode::Observe => "observe",
        uwuwu_usecase::Mode::Live => "live",
    };
    // Query-вьюхи для MCP-инструментов (чтения)
    let boards_cfg: Vec<(String, String)> = plan
        .boards
        .iter()
        .map(|b| (b.project.clone(), b.board.clone()))
        .collect();
    let task_view = Arc::new(uwuwu_usecase::TaskView::new(
        board.clone(),
        boards_cfg.clone(),
        cfg.hub.repo.clone(),
    ));
    // Реестр целей (#1216): milestones hub-репо, префикс [проект] в
    // тайтле; memory-стенд отвечает «не заведены» (GoalsRepo мок-реализация).
    let goals_repo: Arc<dyn uwuwu_usecase::GoalsRepo> = match &memory_hub {
        Some(mem) => mem.clone(),
        None => {
            if let Some(pg) = &pg_hub {
                pg.clone()
            } else {
                github_hub
                    .clone()
                    .expect("github hub построен вне memory-режима")
            }
        }
    };
    let goals_view = Arc::new(uwuwu_usecase::GoalsView::new(
        goals_repo,
        boards_cfg.iter().map(|(p, _)| p.clone()).collect(),
        if pg_hub.is_some() {
            String::new()
        } else {
            format!("https://github.com/{}/milestones", cfg.hub.repo)
        },
    ));
    // PostgreSQL вики и поиска (uwuwu#2216): пул и миграции до адаптеров,
    // одноразовый импорт на буте по метке db_meta (флаг env только до
    // переключения). Вне memory-драйвера DATABASE_URL обязателен (secrets).
    let wiki_pool: Option<deadpool_postgres::Pool> = match memory_hub {
        Some(_) => None,
        None => {
            let pool = pg_pool.clone().expect("pg pool собран выше");
            let bootstrap_flag = std::env::var("UWUWU_WIKI_BOOTSTRAP")
                .map(|v| v == "1")
                .unwrap_or(false);
            wiki::bootstrap::ensure_imported(
                &pool,
                &cfg.hub.repo,
                "main",
                &secrets.gh_token,
                bootstrap_flag,
            )
            .await
            .map_err(|e| e.to_string())?;
            Some(pool)
        }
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
            // github-хаб индексирует и задачи (юзер-стори «по вики/задачам»)
            let issues: Option<Arc<dyn uwuwu_usecase::IssueIndexSource>> = github_hub
                .clone()
                .map(|gh| gh as Arc<dyn uwuwu_usecase::IssueIndexSource>)
                .or_else(|| {
                    pg_hub
                        .clone()
                        .map(|pg| pg as Arc<dyn uwuwu_usecase::IssueIndexSource>)
                });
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

    // Хранилище секретов (#1892): redb рядом со state.json — см. build_secrets_usecase.
    let secrets_usecase = build_secrets_usecase(&cfg, &config_path);

    // Писатель один: комментарий вопроса/ответа публикуется тем же
    // write-путём, что и обычный коммент (#2007).
    let task_writer = Arc::new(uwuwu_usecase::TaskWriteUseCase {
        board: board.clone(),
        fields: field_store,
        boards: boards_cfg.clone(),
        clock: clock.clone(),
        state: state.clone(),
    });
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
        blobs_usecase,
        secrets_usecase,
        task_view,
        goals_view,
        wiki: wiki.clone(),
        questions,
        boards_cfg: boards_cfg.clone(),
        clock: clock.clone(),
        sessions: sessions.clone(),
        search_usecase: search_usecase.clone(),
        clean_journals,
        rename_preimages,
        memory_hub: memory_hub.clone(),
        pg_hub: pg_hub.clone(),
        github_hub: github_hub.clone(),
        spawn_models: spawn_models.clone(),
        projects_checkout: plan
            .boards
            .iter()
            .map(|b| (b.project.clone(), b.checkout.clone()))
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
            boards: boards_cfg.clone(),
        })
    });
    let http_state = Arc::new(api::AppState {
        mode: mode_label,
        wiki_db: wiki_pool.clone(),
        gate_cookie: secrets.opencode_gate_cookie.clone().map(Arc::new),
        ui: ui_state,
    });
    // OAuth 2.1 для MCP-клиентов (#1814): единственный гейт /mcp
    // (#2318). Секция [oauth] отсутствует — None: /mcp fail-closed 401.
    // Секция без env не доезжает сюда: secrets() отказал на старте.
    let mut app = api::http_router(http_state);
    let mut mcp_oauth = None;
    if let (Some(oauth_cfg), Some(password)) = (&cfg.oauth, &secrets.oauth_login_password) {
        let (oauth_routes, gate) = api::build_oauth(
            oauth_cfg,
            password,
            clock.clone(),
            &cfg.state_path(&config_path),
        )
        .await?;
        app = app.merge(oauth_routes);
        mcp_oauth = Some(gate);
    }
    let mcp_state = Arc::new(api::McpState {
        tools: tool_hub,
        oauth: mcp_oauth,
    });
    let app = app.merge(api::mcp_router(mcp_state));

    // ТГ-сигнализация инцидентов и кроновых сбоев (#1281, UC-02): строится
    // до сайдкаров — крон-сайдкар несёт notify в CronUseCase (#1480).
    let notify = cfg
        .tg_notify()
        // run() возвращает String; префикс «конфиг:» сохраняем из Display
        // ConfigError (BootError-конверсия — вне скоупа #1281)
        .map_err(|e| format!("конфиг: {e}"))?
        .map(|(token, chat)| {
            (
                Arc::new(tg::TelegramClient::new(token))
                    as Arc<dyn uwuwu_usecase::tg::TelegramGateway>,
                chat,
            )
        });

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
        notify: notify.clone(),
        board: board.clone(),
        usecase: usecase.clone(),
        semantic_backend: semantic_backend.clone(),
        sweep_days: cfg.sweep_days,
        env_gc_hours: cfg.env_gc_hours,
        env_gc_observe: cfg.env_gc_observe,
        pipeline: cfg.pipeline.clone(),
        compact: cfg.compact.clone(),
    });

    let http_task = tokio::spawn(serve(cfg.port(), app));
    let tick_task = tokio::spawn(tick_loop(TickLoopArgs {
        poll_sec: uwuwu_usecase::runtime_values::poll_sec(),
        plan,
        usecase,
        board: board.clone(),
        sidecars: Arc::new(sidecars),
        notify,
        clock,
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
                sessions,
                models: &usecase.models,
                board: usecase.board.as_ref(),
                task_dreams: task_dreams.as_ref(),
                gone: &gone,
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
    /// ТГ-сигнализация инцидентов сталл-детекта (#1281); None — off.
    notify: Option<(Arc<dyn uwuwu_usecase::tg::TelegramGateway>, i64)>,
    clock: Arc<dyn uwuwu_usecase::Clock>,
}

/// Один инцидент-сигнал (#1281): регистрирует эскалацию в скользящем окне;
/// при превышении порога и истёкшем cooldown — один ТГ-сигнал владельцу
/// (канон «строка сбоя + ТГ» UC-02). [notify] не настроен — громкий лог.
async fn incident_signal(
    notify: &Option<(Arc<dyn uwuwu_usecase::tg::TelegramGateway>, i64)>,
    loudness: &mut IncidentLoudness,
    now_ms: u64,
) {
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
    match notify {
        Some((tg, chat)) => match tg.send_message(*chat, &text).await {
            Ok(()) => tracing::warn!(
                event = "stall.incident_signal",
                escalations = loudness.escalations_in_window(),
                "Инцидент-сигнал владельцу отправлен"
            ),
            Err(e) => tracing::error!(
                event = "stall.incident_signal_failed",
                error = %e,
                "Инцидент-сигнал не отправлен"
            ),
        },
        None => tracing::warn!(
            event = "stall.incident_unnotified",
            escalations = loudness.escalations_in_window(),
            "Инцидент сталл-детекта: [notify] не настроен — сигнала нет"
        ),
    }
}

/// Сигнал лимитного окна (#1477): паузы — не инцидент сбоя, а норма
/// контура; владельцу нужен факт начала окна — один ТГ на окно
/// (порог и кулдаун из [pipeline]). [notify] не настроен — громкий лог.
async fn limit_pause_signal(
    notify: &Option<(Arc<dyn uwuwu_usecase::tg::TelegramGateway>, i64)>,
    loudness: &mut IncidentLoudness,
    now_ms: u64,
    rows_paused: usize,
) {
    if !loudness.register(now_ms) {
        return;
    }
    let text = format!(
        "⏳ uwuwu: лимит квоты провайдера моделей — {rows_paused} строк на лимитной \
         паузе (сталл-детект держит без эскалаций, конвейер продолжит сам \
         после спада процента). Разбор — не нужен."
    );
    match notify {
        Some((tg, chat)) => match tg.send_message(*chat, &text).await {
            Ok(()) => tracing::warn!(
                event = "quota.limit_signal",
                rows = rows_paused,
                "Лимитный сигнал владельцу отправлен"
            ),
            Err(e) => tracing::error!(
                event = "quota.limit_signal_failed",
                error = %e,
                "Лимитный сигнал не отправлен"
            ),
        },
        None => tracing::warn!(
            event = "quota.limit_unnotified",
            rows = rows_paused,
            "Лимитное окно: [notify] не настроен — сигнала нет"
        ),
    }
}

/// Транспортная деградация executor'а (#1312): отказы union-скана за
/// скользящее окно — один ТГ-сигнал владельцу per-executor через тот же
/// инцидент-контур #1281. [notify] не настроен — громкий лог.
async fn executor_unavailable_signal(
    notify: &Option<(Arc<dyn uwuwu_usecase::tg::TelegramGateway>, i64)>,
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
    match notify {
        Some((tg, chat)) => match tg.send_message(*chat, &text).await {
            Ok(()) => tracing::warn!(
                event = "executor.unavailable",
                executor = %incident.executor,
                failures = incident.failures_in_window,
                "Executor-сигнал владельцу отправлен"
            ),
            Err(e) => tracing::error!(
                event = "executor.unavailable_failed",
                executor = %incident.executor,
                error = %e,
                "Executor-сигнал не отправлен"
            ),
        },
        None => tracing::warn!(
            event = "executor.unavailable_unnotified",
            executor = %incident.executor,
            failures = incident.failures_in_window,
            "Executor недоступен: [notify] не настроен — сигнала нет"
        ),
    }
}

/// Потеря работы конвейера (#1980): транспортный отказ действия, который
/// дошёл до `action.failed`. Один сигнал на эпизод; `[notify]` не настроен —
/// честная строка `loss.unnotified`, не «доставлено».
async fn transport_loss_signal(
    notify: &Option<(Arc<dyn uwuwu_usecase::tg::TelegramGateway>, i64)>,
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
    match notify {
        Some((tg, chat)) => match tg.send_message(*chat, &text).await {
            Ok(()) => tracing::warn!(
                event = "loss.signal_sent",
                source = "action",
                count = losses,
                numbers = ?rows,
                "Сигнал потери работы отправлен владельцу"
            ),
            Err(e) => tracing::error!(
                event = "loss.signal_failed",
                source = "action",
                count = losses,
                numbers = ?rows,
                error = %e,
                "Сигнал потери работы не отправлен"
            ),
        },
        None => tracing::warn!(
            event = "loss.unnotified",
            source = "action",
            count = losses,
            numbers = ?rows,
            losses_in_window = loudness.escalations_in_window(),
            "Потеря работы: [notify] не настроен — сигнала нет"
        ),
    }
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
/// сигнал ёмкости: очереди кандидатов гасят волной. [notify] не настроен
/// — громкий лог.
async fn preempt_pressure_signal(
    notify: &Option<(Arc<dyn uwuwu_usecase::tg::TelegramGateway>, i64)>,
    loudness: &mut IncidentLoudness,
    now_ms: u64,
) {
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
    match notify {
        Some((tg, chat)) => match tg.send_message(*chat, &text).await {
            Ok(()) => tracing::warn!(
                event = "cup.preempt_incident_signal",
                escalations = loudness.escalations_in_window(),
                "Сигнал давки CUP отправлен владельцу"
            ),
            Err(e) => tracing::error!(
                event = "cup.preempt_incident_failed",
                error = %e,
                "Сигнал давки CUP не отправлен"
            ),
        },
        None => tracing::warn!(
            event = "cup.preempt_unnotified",
            escalations = loudness.escalations_in_window(),
            "Давка CUP: [notify] не настроен — сигнала нет"
        ),
    }
}

async fn tick_loop(args: TickLoopArgs) {
    let TickLoopArgs {
        poll_sec,
        plan,
        usecase,
        board,
        sidecars,
        notify,
        clock,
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
    loop {
        let started = std::time::Instant::now();
        match usecase.run(&plan).await {
            Ok(outcome) => {
                for _ in 0..outcome.stall_flagged {
                    incident_signal(&notify, &mut loudness, clock.now_ms()).await;
                }
                for _ in 0..outcome.preempts {
                    preempt_pressure_signal(&notify, &mut preempt_loudness, clock.now_ms()).await;
                }
                for executor in &outcome.executors_failed {
                    executor_unavailable_signal(
                        &notify,
                        &mut executor_incidents,
                        executor,
                        clock.now_ms(),
                    )
                    .await;
                }
                if outcome.limit_paused > 0 {
                    limit_pause_signal(
                        &notify,
                        &mut limit_loudness,
                        clock.now_ms(),
                        outcome.limit_paused,
                    )
                    .await;
                }
                if outcome.transport_losses > 0 {
                    if transport_loss_signal(
                        &notify,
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
        if let Err(e) = sidecar_ticks(&sidecars).await {
            tracing::error!(event = "sidecar.failed", error = %e, "Sidecar tick failed");
        }
        tokio::time::sleep(std::time::Duration::from_secs(poll_sec)).await;
    }
}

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
