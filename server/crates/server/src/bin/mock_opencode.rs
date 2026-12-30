//! mock-opencode: эмулятор исполнителя для безопасного дебага конвейера
//! uwuwu-server (без LLM, без Railway, на лаптопе). Контракты — 1:1 с
//! OpencodeClient (crates/server/src/executor/opencode.rs, openapi 2.4.2,
//! перепроверка #1779 + пин агента слота из 2.3.2, #1300).
//!
//! Пин дрейфа (#1329): маршруты пинятся tests/mock_route_coverage.rs
//! (манифест src/mock_routes.rs + проб реального бинаря) — новый вызов
//! клиента без мок-роута красный на self-check, стенд не доходит.
//!
//! Сценарии (MOCK_MODE):
//!   plain  — сессии живут, промпты обновляют активность (wakeup-тесты)
//!   agent  — «агент» отрабатывает по роли: коммент+task_edit через MCP
//!            uwuwu (полный цикл конвейера без LLM), outcome succeeded
//!   storm  — сессии мгновенно прерываются с 0 токенов (пустышки —
//!            проверка SpawnLoop/attention/дример-фильтра)
//!   dead   — созданные сессии сразу 404 (dead-respawn путь)
//!   gate   — гейт-заглушка #1160: исполнитель жив, но без-cookie гейт
//!            отдаёт 200 + text/html «Войти» на GET и 405 без тела на
//!            POST (живая проба Caddy @nologin) — окно заглушки: скан
//!            не «успешно пуст», а Err → слепой hold спавна
//!   busy   — сессии не отвечают: ход «висит» (message_tail без finish →
//!            busy по контракту сервера, #1231) — носитель busy-жертв
//!            преемпшена CUP (#1259 e2e); abort снимает ход
//!
//! lost-ручки стенда (#1288, dev-ручки тестировщика):
//!   MOCK_PROMPT_404_AFTER=N — после N успешных доставок все следующие
//!     prompt → 404 при живом list (serve-рассинхрон инцидента #16:
//!     «проба Alive, доставка отказывает») — десинк-ветка lost-контура;
//!   POST /api/lost {"directory": dir} — сессии с этой directory в
//!     классе lost: GET 200 (probe Alive), list скрывает, prompt/
//!     switch_agent → 404 — lost-resurrection-ветка (юнит-класс T2
//!     живьём); включается ПОСЛЕ успешного спавна.
//!   POST /api/session/{id}/compaction {"ms": age} — незавершённая
//!     компакция (#1857): running-сообщение свежайшим в хвосте
//!     (сталл-гейт компакции); {"ms": 0} — маркер снят.
//!   POST /api/session/{id}/turn-outcome {"form":"idle_failed"|"assistant_aborted",
//!     "ms": age, "error": {...}} (#2793) — терминальный хвост мёртвого/
//!     прерванного хода (idle failed+error или assistant aborted) для
//!     пробы хода на стенде; {"clear": true} — снят.
//!
//! Env: MOCK_MODE (деф. plain), MOCK_PORT (8099 — дефолт standalone-ручного
//!      запуска; скрипты стенда порт подбирают/передают явно, #1304),
//!      MOCK_STEP_MS (1500), MOCK_MCP_URL (http://127.0.0.1:8090),
//!      MOCK_MCP_TOKEN («»; если задан MOCK_MCP_TOKEN_FILE — токен
//!      перечитывается из файла на каждый вызов, #2318: shell-стенды
//!      кладут свежий OAuth-токен после каждого рестарта сервера),
//!      MOCK_VERDICTS («plan:request_changes;result:request_changes;...») —
//!      сценарные вердикты ревью-стадий по порядку (ре-энтри-циклы);
//!      ключ «test-review:request_changes» — находки тест-ревьювера
//!      (#1413), ключ «test:review» — pass теста без тест-коммитов.
//!
//! Запуск рядом с локальным uwuwu-server (executor.url = http://127.0.0.1:8099).

use axum::{
    extract::{Path, Query},
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[path = "mock_opencode/agent.rs"]
mod agent;
#[path = "mock_opencode/agent_act.rs"]
mod agent_act;
#[path = "mock_opencode/control.rs"]
mod control;
#[path = "mock_opencode/listings.rs"]
mod listings;
#[path = "mock_opencode/logic.rs"]
mod logic;
#[path = "mock_opencode/pair_rows.rs"]
mod pair_rows;
#[path = "mock_opencode/prompt.rs"]
mod prompt;
#[path = "mock_opencode/routes.rs"]
mod routes;
#[path = "mock_opencode/routes_drive.rs"]
mod routes_drive;
#[path = "mock_opencode/routes_mcp.rs"]
mod routes_mcp;
#[path = "mock_opencode/routes_session.rs"]
mod routes_session;
#[path = "mock_opencode/sessions.rs"]
mod sessions;
#[path = "mock_opencode/state.rs"]
mod state;
#[path = "mock_opencode/tail.rs"]
mod tail;
#[path = "mock_opencode/terminal.rs"]
mod terminal;

use listings::export;
#[cfg(test)]
use logic::{action_for_status, stage_action_of_prompt, task_number_of, wave_numbers};
use prompt::prompt;
use routes::{build_router, RouteCtx};
use sessions::{create_session, switch_agent, switch_model};
use state::{cfg, now_ms, session_is_lost, MockSession, Store};
#[cfg(test)]
use tail::message_tail;
#[cfg(test)]
use tail::message_tail_q;
use tail::MessageQuery;

type Resp = (StatusCode, Json<Value>);

#[tokio::main]
async fn main() {
    // json-формат: единый парсинг логов мока и сервера в e2e-инвариантах
    // (lifecycle-пин «create + начальный prompt — один исполнитель», #1248)
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let mode = cfg("MOCK_MODE", "plain");
    let step_ms: u64 = cfg("MOCK_STEP_MS", "1500").parse().unwrap_or(1500);
    let mcp_url = cfg("MOCK_MCP_URL", "http://127.0.0.1:8090");
    let mcp_token = cfg("MOCK_MCP_TOKEN", "");
    let port: u16 = cfg("MOCK_PORT", "8099").parse().unwrap_or(8099);
    let prompt_404_after: u64 = cfg("MOCK_PROMPT_404_AFTER", "0").parse().unwrap_or(0);
    let turn_stream_ms: u64 = cfg("MOCK_TURN_STREAM_MS", "1200").parse().unwrap_or(1200);
    let turn_trap_ms: u64 = cfg("MOCK_TURN_TRAP_MS", "3500").parse().unwrap_or(3500);

    let store = Arc::new(Store {
        verdicts: Mutex::new(
            cfg("MOCK_VERDICTS", "")
                .split(';')
                .filter(|v| v.contains(':'))
                .map(str::to_string)
                .collect(),
        ),
        lost_directory: Mutex::new(String::new()),
        prompt_404_after,
        prompt_ok: AtomicU64::new(0),
        turn_stream_ms,
        turn_trap_ms,
        mcp_status: Mutex::new(cfg("MOCK_MCP_STATUS", "connected")),
        ..Store::default()
    });
    let verdicts_left = store.verdicts.lock().expect("verdicts").len();
    let counter = Arc::new(AtomicU64::new(1));
    // случайный префикс id: инстансы на стенде не должны делить id-пространство
    // (second source #1163 матчит сессии по id в union-скане — коллизия
    // детерминированных id двух моков ложноположительно «знает» чужую сессию)
    let id_salt = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();

    let app = build_router(RouteCtx {
        store: store.clone(),
        counter,
        salt: id_salt,
        mode: mode.clone(),
        step_ms,
        mcp_url: mcp_url.clone(),
        mcp_token: mcp_token.clone(),
    });

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .expect("bind mock port");
    // up-лог строго после успешного бинда, с фактическим адресом: занятый
    // порт больше не маскируется «up + паника» (#1304); requested_port —
    // что просили (оверрайд/дефолт), port — что реально слушаем
    let bound = listener.local_addr().expect("mock local addr");
    tracing::info!(event = "mock.started", %mode, requested_port = port,
        port = bound.port(), mcp_url = %mcp_url,
        verdicts_left,
        prompt_404_after = store.prompt_404_after,
        "mock-opencode up");
    axum::serve(listener, app).await.expect("mock serve");
}

#[cfg(test)]
#[path = "mock_opencode/tests.rs"]
mod tests;
