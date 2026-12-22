//! Общий харнес e2e-стендов uwuwu-server: живой сервер + mock_opencode
//! на свободных портах, ожидание health, MCP-вызовы и хвост лога.
//! Вынесен из quota_limit_pause_stand_e2e.rs — делится с e2e-стендами
//! (cron, quota, model_alias, env-gc).
//! Каждый integration-таргет компилирует модуль целиком — не таргетные
//! хелперы мертвы локально, не по факту (lint-уровень унаследован от common).

use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// То, чем один стенд отличается от другого: секции конфига и env сервера.
pub struct StandOptions<'a> {
    /// Томл перед первой секцией: верхнеуровневые ключи (например,
    /// `env_gc_hours`) или секции (например, `[quota]`).
    /// Пустая строка — дополнительных ключей/секций нет. Верхнеуровневые
    /// ключи обязаны стоять до первой секции — иначе распарсились бы
    /// в чужую таблицу. Маркер `{port}` заменяется на
    /// реальный порт стенда — секции типа `[oauth]` (issuer/resource)
    /// обязаны указывать на живой слушатель.
    pub config_extra: &'a str,
    /// Env сервера сверх базового (сид памяти, документы memory-hub и т.п.).
    pub server_env: &'a [(&'a str, &'a str)],
    /// Содержимое state.json, записанное до старта сервера.
    pub pre_state: Option<&'a str>,
    /// Тестовый прокси перед моком: писать тела запросов в `<dir>/capture.jsonl`.
    /// Нужен, чтобы увидеть модель, которую сервер кладёт в POST /api/session
    /// (сам mock_opencode модель в лог не пишет).
    pub capture_sessions: bool,
    /// Env мока этого стенда: явные настройки теста. Ставятся поверх
    /// окружения, которое мок наследует от тест-процесса (запуск без
    /// `env_clear`: шелл и `MOCK_*` теста мок видит); сам харнес process-env
    /// не читает. `{port}` заменяется на порт сервера стенда (как у
    /// `config_extra`).
    pub mock_env: &'a [(&'a str, &'a str)],
}

pub struct Stand {
    pub dir: PathBuf,
    pub mock: Child,
    pub server: Child,
    pub port: u16,
    pub mock_port: u16,
    /// Access-токен OAuth, выданный харнесом после старта сервера (#2318):
    /// единственный кред для /mcp в стендах.
    pub token: String,
}

impl Drop for Stand {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.mock.kill();
        let _ = self.server.wait();
        let _ = self.mock.wait();
        // Владелец каталога — Stand (#2273): зелёный путь убирает, а
        // падение потока или UWUWU_KEEP_STAND=1 оставляют улику с логами
        // и называют путь в stderr — иначе красный стенд разбирают вслепую.
        if stand_dir_kept() {
            eprintln!("stand dir kept: {}", self.dir.display());
        } else {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// Каталог стенда удержать, а не убрать: поток падает (unwind) или
/// оператор попросил улику env-переменной (образец — `KEEP=1` в
/// `server/ops/stand/e2e.sh`).
fn stand_dir_kept() -> bool {
    std::thread::panicking() || std::env::var("UWUWU_KEEP_STAND").ok().as_deref() == Some("1")
}

/// Каталог стенда: `<temp>/<tag>-<pid>`, пре-вайп и создание внутри.
/// Инвариант тега (#2273): тег обязан различать тесты внутри одного
/// бинаря — pid общий на бинарь, параллельные тесты одного файла несут
/// разные теги. Владелец каталога после спавна — `Stand` (Drop убирает
/// или удерживает с названным путём).
pub fn stand_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("stand dir");
    dir
}

/// Падение спавна до рождения `Stand` (#2273): при unwind называет
/// каталог той же строкой, что Drop у Stand. Снимается (disarm) сразу
/// после конструкции Stand — дальше владение у него.
struct DirKeepOnPanic {
    dir: PathBuf,
    armed: bool,
}

impl Drop for DirKeepOnPanic {
    fn drop(&mut self) {
        if self.armed && std::thread::panicking() {
            eprintln!("stand dir kept: {}", self.dir.display());
        }
    }
}

/// Дочь, уже заспавненная до конструкции `Stand`: при unwind убивается
/// и убирается, а не становится сиротой. Снимается при переносе в Stand.
struct KillOnDrop {
    child: Option<Child>,
}

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub fn e2e_enabled() -> bool {
    std::env::var("UWUWU_E2E").ok().as_deref() == Some("1")
}

/// Свободный TCP-порт (бинд :0, слушатель сразу отпускается — стендовые
/// гонки портов закрыты повторными попытками health/старта).
fn free_port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .expect("bind :0")
        .local_addr()
        .expect("local_addr")
        .port()
}

fn bin_exe(name: &str) -> PathBuf {
    std::env::var(format!("CARGO_BIN_EXE_{name}"))
        .unwrap_or_else(|_| {
            panic!("CARGO_BIN_EXE_{name} не задан — собери бинари (cargo build --bins)")
        })
        .into()
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Один запрос, перехваченный тестовым прокси.
struct CapturedRequest {
    method: String,
    path: String,
    body: Vec<u8>,
    auth: Option<String>,
    ctype: Option<String>,
}

/// Стартовая строка и нужные заголовки: (Content-Length, описание запроса).
fn request_meta(head: &str) -> Option<(usize, CapturedRequest)> {
    let mut meta = CapturedRequest {
        method: String::new(),
        path: String::new(),
        body: Vec::new(),
        auth: None,
        ctype: None,
    };
    let mut content_len = 0usize;
    for (index, line) in head.lines().enumerate() {
        if index == 0 {
            let mut parts = line.split_whitespace();
            meta.method = parts.next()?.to_string();
            meta.path = parts.next()?.to_string();
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if key.eq_ignore_ascii_case("content-length") {
            content_len = value.parse().unwrap_or(0);
        } else if key.eq_ignore_ascii_case("authorization") {
            meta.auth = Some(value.to_string());
        } else if key.eq_ignore_ascii_case("content-type") {
            meta.ctype = Some(value.to_string());
        }
    }
    Some((content_len, meta))
}

/// Прочитать HTTP-запрос целиком: шапка, тело по Content-Length.
async fn read_captured(client: &mut tokio::net::TcpStream) -> Option<CapturedRequest> {
    let mut data = Vec::new();
    let mut buf = [0u8; 4096];
    let head_end = loop {
        if let Some(pos) = find_subslice(&data, b"\r\n\r\n") {
            break pos + 4;
        }
        let n = client.read(&mut buf).await.ok()?;
        if n == 0 || data.len() > 1024 * 1024 {
            return None;
        }
        data.extend_from_slice(&buf[..n]);
    };
    let head = String::from_utf8_lossy(&data[..head_end]);
    let (content_len, mut meta) = request_meta(&head)?;
    while data.len() < head_end + content_len {
        let n = client.read(&mut buf).await.ok()?;
        if n == 0 {
            break;
        }
        data.extend_from_slice(&buf[..n]);
    }
    meta.body = data[head_end..].to_vec();
    Some(meta)
}

/// Записать запрос в JSONL и передать моку, ответ вернуть клиенту.
async fn pass_through(
    client: &mut tokio::net::TcpStream,
    req: CapturedRequest,
    mock_port: u16,
    capture: &Path,
    http: &reqwest::Client,
) {
    let rec = json!({
        "method": req.method,
        "path": req.path,
        "body": serde_json::from_slice::<Value>(&req.body).unwrap_or(Value::Null),
    });
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(capture)
    {
        let _ = writeln!(file, "{rec}");
    }
    let Ok(method) = req.method.parse::<reqwest::Method>() else {
        return;
    };
    let mut forward = http.request(method, format!("http://127.0.0.1:{mock_port}{}", req.path));
    if let Some(value) = req.auth {
        forward = forward.header("authorization", value);
    }
    if let Some(value) = req.ctype {
        forward = forward.header("content-type", value);
    }
    if !req.body.is_empty() {
        forward = forward.body(req.body);
    }
    let Ok(resp) = forward.send().await else {
        return;
    };
    let status = resp.status();
    let bytes = resp.bytes().await.unwrap_or_default();
    let mut out = format!(
        "HTTP/1.1 {} {}\r\ncontent-type: application/json\r\n\
         content-length: {}\r\nconnection: close\r\n\r\n",
        status.as_u16(),
        status.canonical_reason().unwrap_or(""),
        bytes.len()
    )
    .into_bytes();
    out.extend_from_slice(&bytes);
    let _ = client.write_all(&out).await;
}

/// Прозрачный HTTP-прокси перед моком (только тесты): ловит method/path/body
/// и пишет их в JSONL, после чего передаёт запрос моку как есть. Позволяет
/// увидеть модель из карты сервера в живом POST /api/session.
async fn capture_proxy(mock_port: u16, capture: PathBuf) -> u16 {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("capture proxy bind");
    let port = listener.local_addr().expect("local_addr").port();
    let http = reqwest::Client::new();
    tokio::spawn(async move {
        loop {
            let Ok((mut client, _)) = listener.accept().await else {
                continue;
            };
            let Some(req) = read_captured(&mut client).await else {
                continue;
            };
            pass_through(&mut client, req, mock_port, &capture, &http).await;
        }
    });
    port
}

pub async fn spawn_stand(dir: &Path, opts: StandOptions<'_>) -> Stand {
    spawn_stand_tweaked(dir, opts, &|_| {}).await
}

/// Стенд с точечной правкой собранного `config.toml`: ключи, которые общая
/// `RUNTIME_CFG` задаёт фиксированно (например, выключатель механизма
/// вопросов #2007). Шов — только тестовый: прод-конфиг не тронут.
pub async fn spawn_stand_tweaked(
    dir: &Path,
    opts: StandOptions<'_>,
    tweak: &dyn Fn(&mut String),
) -> Stand {
    // Гард каталога — первой строкой: любое падение спавна ниже (порт,
    // прокси, замыкание, конфиг, логи, exe, дети, health, OAuth) идёт
    // через unwind при живом каталоге (#2273).
    let mut keep_guard = DirKeepOnPanic {
        dir: dir.to_path_buf(),
        armed: true,
    };
    let server_port = free_port();
    let mock_port = free_port();
    // config_extra — до первой секции: верхнеуровневые ключи (env_gc_hours)
    // и секции ([quota]) валидны только вне чужих таблиц.
    let executor_port = if opts.capture_sessions {
        capture_proxy(mock_port, dir.join("capture.jsonl")).await
    } else {
        mock_port
    };
    // OAuth-секция харнеса (#2318): стенд без своей [oauth] получает
    // loopback-секцию на свой порт; пароль — env сервера ниже.
    let oauth_cfg = if opts.config_extra.contains("[oauth]") {
        String::new()
    } else {
        "[oauth]\nissuer = \"http://127.0.0.1:{port}\"\nresource = \"http://127.0.0.1:{port}/mcp\"\npassword_env = \"UWUWU_OAUTH_LOGIN_PASSWORD\"\n".to_string()
    };
    let config_extra = format!("{}{oauth_cfg}", opts.config_extra);
    // #2475: маршрута и карт моделей в конфиге больше нет — memory-
    // источник сервера (устройство mock) берёт адрес мока из env
    // UWUWU_EXECUTOR_URL ниже, модели — стендовая фикстура.
    let mut config = format!(
        "mode = \"live\"\npoll_sec = 10\nport = {server_port}\n\n\
         {config_extra}\
         {runtime}\
         [policy]\ncup = 2\n\n[policy.peak]\nenabled = false\nstart_min = 360\nend_min = 600\n\n\
         [[project]]\nname = \"stand\"\nrepo = \"e2e/stand\"\n\
         checkout = \"{dir}/checkout\"\nenv_root = \"{dir}\"\n",
        config_extra = config_extra.replace("{port}", &server_port.to_string()),
        runtime = super::RUNTIME_CFG,
        dir = dir.display()
    );
    tweak(&mut config);
    std::fs::create_dir_all(dir.join("checkout")).expect("checkout");
    std::fs::write(dir.join("config.toml"), config).expect("config");
    if let Some(raw) = opts.pre_state {
        std::fs::write(dir.join("state.json"), raw).expect("pre-state");
    }

    let server_log = std::fs::File::create(dir.join("server.log")).expect("server log");
    let mut server_cmd = Command::new(bin_exe("uwuwu-server"));
    server_cmd
        .env("UWUWU_SERVER_CONFIG", dir.join("config.toml"))
        .env("UWUWU_SERVER_STATE", dir.join("state.json"))
        .env("UWUWU_OAUTH_LOGIN_PASSWORD", "e2e")
        .env("UWUWU_OPENCODE_PASSWORD", "e2e")
        .env("GH_TOKEN", "e2e-dummy-token")
        .env("UWUWU_HUB_DRIVER", "memory")
        .env(
            "UWUWU_EXECUTOR_URL",
            format!("http://127.0.0.1:{executor_port}"),
        )
        .env("RUST_LOG", "info");
    for (name, value) in opts.server_env {
        server_cmd.env(name, value);
    }
    let oauth_password = opts
        .server_env
        .iter()
        .find(|(name, _)| *name == "UWUWU_OAUTH_LOGIN_PASSWORD")
        .map(|(_, value)| *value)
        .unwrap_or("e2e")
        .to_string();
    let server = server_cmd
        .stdout(Stdio::from(
            server_log.try_clone().expect("server log clone"),
        ))
        .stderr(Stdio::from(server_log))
        .spawn()
        .expect("spawn uwuwu-server");
    // Сервер уже жив, Stand ещё нет: падение health/OAuth ниже обязано
    // убить его при unwind (порядок дропов: сначала дети, потом
    // сообщение о каталоге — keep_guard объявлен раньше).
    let mut server_guard = KillOnDrop {
        child: Some(server),
    };

    let http = reqwest::Client::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    assert!(
        health(&http, server_port, deadline).await,
        "сервер стенда не поднялся\n{}",
        log_tail(&dir.join("server.log"))
    );
    // Токен до мока: мок в agent-режиме ходит в /mcp с MOCK_MCP_TOKEN,
    // а токен существует только после OAuth-флоу живого сервера.
    let token = oauth_access_token(server_port, &oauth_password)
        .await
        .expect("OAuth-флоу харнеса");

    let mock_log = std::fs::File::create(dir.join("mock.log")).expect("mock log");
    let mut mock_cmd = Command::new(bin_exe("mock_opencode"));
    mock_cmd
        .env("MOCK_MODE", "plain")
        .env("MOCK_PORT", mock_port.to_string())
        .env("MOCK_STEP_MS", "500");
    // Env мока стенда: харнес process-env сам не читает, значения ставятся
    // поверх окружения, которое мок наследует от тест-процесса (шелл и
    // `MOCK_*` видны) — нужное тест задаёт явно в `mock_env`. Кроме env
    // стенда харнес закрепляет `MOCK_PORT`, `MOCK_STEP_MS=500` (дефолт
    // мока — 1500) и `MOCK_MCP_TOKEN` выданным токеном.
    for (name, value) in opts.mock_env {
        mock_cmd.env(name, value.replace("{port}", &server_port.to_string()));
    }
    mock_cmd.env("MOCK_MCP_TOKEN", &token);
    let mock = mock_cmd
        .stdout(Stdio::from(mock_log.try_clone().expect("mock log clone")))
        .stderr(Stdio::from(mock_log))
        .spawn()
        .expect("spawn mock_opencode");
    // Как и у сервера выше, мок под KillOnDrop до передачи в Stand:
    // падение этой пробы при unwind не оставляет мока-сироты.
    let mut mock_guard = KillOnDrop { child: Some(mock) };
    // Готовность мока: spawn() не означает bind — первые обращения стенда
    // к моку (создание внешней сессии #2007) иначе упираются в
    // connection refused гонкой старта. Проба — листинг сессий.
    let mock_deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let ready = http
            .get(format!("http://127.0.0.1:{mock_port}/api/session?limit=1"))
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .is_ok_and(|resp| resp.status().is_success());
        if ready {
            break;
        }
        assert!(
            Instant::now() < mock_deadline,
            "мок стенда не поднялся\n{}",
            log_tail(&dir.join("mock.log"))
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    // Дальше владение у Stand: гарды снимаются, дети переезжают в него.
    keep_guard.armed = false;
    Stand {
        dir: dir.to_path_buf(),
        mock: mock_guard.child.take().expect("мок ещё под гардом"),
        server: server_guard.child.take().expect("server ещё под гардом"),
        port: server_port,
        mock_port,
        token,
    }
}

pub fn log_tail(path: &Path) -> String {
    let binding = std::fs::read_to_string(path).unwrap_or_default();
    let lines: Vec<&str> = binding.lines().collect();
    let start = lines.len().saturating_sub(30);
    lines[start..].join("\n")
}

/// События JSON-лога сервера с именем `event` в порядке файла.
pub fn log_events(log: &Path, event: &str) -> Vec<Value> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|v| v["fields"]["event"] == event)
        .collect()
}

/// Последнее событие `event` в логе сервера.
pub fn last_log_event(log: &Path, event: &str) -> Option<Value> {
    log_events(log, event).pop()
}

/// События `event` строго после последней строки `anchor_event`.
pub fn log_events_after(log: &Path, event: &str, anchor_event: &str) -> Vec<Value> {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    let mut after = false;
    let mut out = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v["fields"]["event"] == anchor_event {
            after = true;
            out.clear();
        } else if after && v["fields"]["event"] == event {
            out.push(v);
        }
    }
    out
}

/// Ждать условие по живому логу до deadline; таймаут — tail лога.
pub async fn wait_log<F>(deadline: Instant, log: &Path, what: &str, mut cond: F)
where
    F: FnMut() -> bool,
{
    loop {
        if cond() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{what} не наступило\n{}",
            log_tail(log)
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn health(http: &reqwest::Client, port: u16, deadline: Instant) -> bool {
    while Instant::now() < deadline {
        if let Ok(resp) = http
            .get(format!("http://127.0.0.1:{port}/health"))
            .timeout(Duration::from_secs(2))
            .send()
            .await
        {
            if resp.status().is_success() {
                return true;
            }
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    false
}

/// Сырой JSON-RPC вызов по проводу стенда (#2331): нужен тестам,
/// которым важно isError и tools/list, а не только текст ответа.
pub async fn mcp_raw(
    http: &reqwest::Client,
    port: u16,
    token: &str,
    method: &str,
    params: Value,
) -> Value {
    let resp = http
        .post(format!("http://127.0.0.1:{port}/mcp"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params,
        }))
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .expect("MCP POST");
    resp.json().await.expect("MCP JSON")
}

/// Вызов тула с флагом ошибки: (is_error, текст).
pub async fn mcp_call_full(
    http: &reqwest::Client,
    port: u16,
    token: &str,
    tool: &str,
    args: Value,
) -> (bool, String) {
    let body = mcp_raw(
        http,
        port,
        token,
        "tools/call",
        json!({ "name": tool, "arguments": args }),
    )
    .await;
    let is_error = body["result"]["isError"].as_bool().unwrap_or(false);
    let text = body["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    (is_error, text)
}

pub async fn mcp_call(
    http: &reqwest::Client,
    port: u16,
    token: &str,
    tool: &str,
    args: Value,
) -> String {
    let resp = http
        .post(format!("http://127.0.0.1:{port}/mcp"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": tool, "arguments": args }
        }))
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .expect("MCP POST");
    let body: Value = resp.json().await.expect("MCP JSON");
    body["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Полный OAuth-флоу харнеса (#2318 S2): DCR → authorize → login
/// владельцем → consent → code → token (PKCE S256). Сжатая копия
/// флоу oauth_stand_e2e без discovery-ассертов: стендам нужен только
/// живой access-токен. Пути AS известны (support.rs/oauth-роутер).
pub async fn oauth_access_token(port: u16, password: &str) -> Result<String, String> {
    oauth_access_token_named(port, password, None).await
}

/// Тот же OAuth-флоу с именем DCR-клиента (#2789): снимок автора
/// транспорта тогда равен имени — стенд может объявить клиента
/// фабричным через `[oauth] factory_actor_refs` конфига.
pub async fn oauth_access_token_named(
    port: u16,
    password: &str,
    client_name: Option<&str>,
) -> Result<String, String> {
    use base64::Engine as _;
    use sha2::{Digest, Sha256};

    const CALLBACK: &str = "http://localhost:8787/callback";
    let base = format!("http://127.0.0.1:{port}");
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    let enc = |s: &str| {
        s.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    (b as char).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect::<String>()
    };
    let hidden = |page: &str, name: &str| -> Result<String, String> {
        let marker = format!("name=\"{name}\" value=\"");
        let start = page
            .find(&marker)
            .ok_or_else(|| format!("поле {name} не найдено на странице"))?
            + marker.len();
        let rest = &page[start..];
        let end = rest.find('"').ok_or("закрывающая кавычка поля")?;
        Ok(rest[..end]
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&amp;", "&"))
    };

    // DCR.
    let mut dcr = json!({
        "redirect_uris": [CALLBACK],
        "grant_types": ["authorization_code", "refresh_token"],
        "token_endpoint_auth_method": "none",
    });
    if let Some(name) = client_name {
        dcr["client_name"] = json!(name);
    }
    let resp = http
        .post(format!("{base}/register"))
        .json(&dcr)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if resp.status() != reqwest::StatusCode::CREATED {
        return Err(format!("DCR: статус {}", resp.status()));
    }
    let reg: Value = resp.json().await.map_err(|e| e.to_string())?;
    let client_id = reg["client_id"]
        .as_str()
        .ok_or("DCR без client_id")?
        .to_string();

    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".to_string();
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(Sha256::digest(verifier.as_bytes()));
    let auth_url = format!(
        "{base}/authorize?response_type=code&client_id={client_id}&redirect_uri={}&code_challenge={challenge}&code_challenge_method=S256&resource={}&scope=mcp%3Atools",
        enc(CALLBACK),
        enc(&format!("{base}/mcp")),
    );

    // Анонимный authorize → 303 на логин.
    let resp = http
        .get(&auth_url)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let login_url = resp
        .headers()
        .get("location")
        .ok_or("authorize без location")?
        .to_str()
        .map_err(|e| e.to_string())?
        .to_string();

    // Логин владельца: страница → POST → сессионная кука.
    let page = http
        .get(format!("{base}{login_url}"))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .text()
        .await
        .map_err(|e| e.to_string())?;
    let nonce = hidden(&page, "nonce")?;
    let next = hidden(&page, "next")?;
    let resp = http
        .post(format!("{base}/oauth/login"))
        .form(&json!({"next": next, "nonce": nonce, "password": password}))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let cookie = resp
        .headers()
        .get("set-cookie")
        .ok_or("логин без Set-Cookie")?
        .to_str()
        .map_err(|e| e.to_string())?
        .split(';')
        .next()
        .unwrap_or_default()
        .to_string();

    // Согласие → код на callback.
    let page = http
        .get(&auth_url)
        .header("Cookie", &cookie)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .text()
        .await
        .map_err(|e| e.to_string())?;
    let csrf = hidden(&page, "csrf_token")?;
    let return_to = hidden(&page, "return_to")?;
    let resp = http
        .post(format!("{base}/oauth/consent"))
        .header("Cookie", &cookie)
        .form(&json!({"csrf_token": csrf, "return_to": return_to, "action": "allow"}))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let back = resp
        .headers()
        .get("location")
        .ok_or("consent без location")?
        .to_str()
        .map_err(|e| e.to_string())?
        .to_string();
    let resp = http
        .get(format!("{base}{back}"))
        .header("Cookie", &cookie)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let redirect = resp
        .headers()
        .get("location")
        .ok_or("authorize после согласия без location")?
        .to_str()
        .map_err(|e| e.to_string())?
        .to_string();
    let code = redirect
        .split('?')
        .nth(1)
        .and_then(|q| {
            q.split('&').find_map(|pair| {
                pair.split_once('=')
                    .and_then(|(k, v)| (k == "code").then(|| v.to_string()))
            })
        })
        .ok_or("redirect без code")?;

    // Обмен кода на токены.
    let resp = http
        .post(format!("{base}/token"))
        .form(&json!({
            "grant_type": "authorization_code",
            "code": code,
            "client_id": client_id,
            "redirect_uri": CALLBACK,
            "code_verifier": verifier,
            "resource": format!("{base}/mcp"),
        }))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if resp.status() != reqwest::StatusCode::OK {
        return Err(format!("token: статус {}", resp.status()));
    }
    let tokens: Value = resp.json().await.map_err(|e| e.to_string())?;
    tokens["access_token"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "token без access_token".to_string())
}
