//! Одноразовый импорт вики одним GET tarball коммита (uwuwu#2216, S4).
//! Модуль переехал из wiki/tarball_grep.rs (#2053): боевой docs_grep
//! читает снимок из PostgreSQL, здесь остался только разбор архива для
//! импорта на буте. Сносится в срезе S6 вместе с bootstrap.
//!
//! Один запрос на вызов, sha из префикса архива, codeload-редирект идёт
//! внутри reqwest. Никаких HTTP-моков (ADR-110): здесь живут чистые функции
//! URL/отбора/предиката повтора и разбора, проверяемые на архивах из памяти.

use reqwest::StatusCode;
use std::io::Read;
use std::time::{Duration, Instant};
use uwuwu_usecase::runtime_values as cfg;
use uwuwu_usecase::{sanitize_slug, BulkDoc, UsecaseError, UsecaseResult};

/// Все рабочие числа приходят из `[github]` config.toml (uwuwu#1726).
/// Таймаута здесь нет: он задан один раз на HTTP-клиенте адаптера.
struct BulkCfg {
    url: String,
    deadline: Duration,
    pause: Duration,
    attempts: u32,
    docs_cap: usize,
    text_cap: usize,
}

impl BulkCfg {
    fn from_runtime(repo: &str, branch: &str) -> Self {
        Self {
            url: tarball_url(repo, branch),
            deadline: Duration::from_secs(cfg::docs_grep_deadline_secs()),
            pause: Duration::from_millis(cfg::transport_retry_pause_ms()),
            attempts: cfg::transport_retry_attempts().max(1),
            docs_cap: cfg::docs_grep_docs_cap(),
            text_cap: cfg::docs_grep_text_cap_bytes(),
        }
    }
}

/// Один REST-вызов на вызов тула: 1 очко core-квоты вместо 1600.
pub(crate) fn tarball_url(repo: &str, branch: &str) -> String {
    format!("https://api.github.com/repos/{repo}/tarball/{branch}")
}

/// Причина отказа, по которой решается повтор. Таймаут не ретраится:
/// после него бюджет уже израсходован, вызов всё равно упрется в дедлайн.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RetryKind {
    Transport,
    Timeout,
    Status(StatusCode),
}

/// Повтор — только на быстрый обрыв транспорта и short-lived 5xx.
/// 403/429 классифицируются `gherr` до этого и никогда не ретраятся;
/// ошибка разбора архива не ретраится (отказ без частичного ответа).
pub(crate) fn should_retry(kind: RetryKind) -> bool {
    match kind {
        RetryKind::Transport => true,
        RetryKind::Timeout => false,
        RetryKind::Status(s) => matches!(s.as_u16(), 502 | 504),
    }
}

/// Повтор возможен, только если осталось время на паузу; перед самой
/// попыткой цикл ещё раз сверит дедлайн. Полный таймаут клиента на втором
/// запросе не перекрывается: при `timeout == deadline` повтор после быстрого
/// отказа может довести вызов до `pause + timeout`, а не до дедлайна.
fn retry_allowed(kind: RetryKind, attempt: u32, conf: &BulkCfg, elapsed: Duration) -> bool {
    attempt < conf.attempts
        && should_retry(kind)
        && elapsed
            .checked_add(conf.pause)
            .is_some_and(|after_pause| after_pause < conf.deadline)
}

/// Sha — последние 40 hex-знаков первого компонента пути архива.
pub(crate) fn sha_from_path(path: &str) -> Result<String, String> {
    let first = path.split('/').next().unwrap_or_default();
    let tail = first
        .get(first.len().saturating_sub(40)..)
        .unwrap_or_default();
    if first.len() <= 40 || !uwuwu_usecase::docs_grep::is_sha40(tail) {
        return Err(format!("archive prefix «{first}» has no 40-hex sha tail"));
    }
    Ok(tail.to_string())
}

/// Путь записи → слаг дока; None — не обычный файл `.md` под `docs/`.
pub(crate) fn doc_slug_from_path(path: &str, root: &str) -> Option<String> {
    let rest = path.strip_prefix(root)?.trim_start_matches('/');
    let relative = rest.strip_prefix("docs/")?;
    let slug = relative.strip_suffix(".md")?;
    let clean = sanitize_slug(slug);
    (!clean.is_empty()).then_some(clean)
}

/// Чтение снимка: загрузка с ретраем, затем потоковый разбор gzip/tar.
/// Возврат только при полном успехе: любая ошибка чтения записи — отказ.
pub(crate) async fn fetch_snapshot(
    http: &reqwest::Client,
    token: &str,
    repo: &str,
    branch: &str,
) -> UsecaseResult<(String, Vec<BulkDoc>)> {
    let conf = BulkCfg::from_runtime(repo, branch);
    let started = Instant::now();
    let body = fetch_body(http, token, &conf, started).await?;
    decode_snapshot(&body, &conf, started)
}

/// Один GET на попытку (до двух по конфигу): статусы 403/429 идут через
/// `gherr` без ретрая, 502/504 и обрыв транспорта — короткий повтор.
async fn fetch_body(
    http: &reqwest::Client,
    token: &str,
    conf: &BulkCfg,
    started: Instant,
) -> UsecaseResult<Vec<u8>> {
    for attempt in 1..=conf.attempts {
        if started.elapsed() > conf.deadline {
            return Err(deadline_error(&conf.deadline, started.elapsed()));
        }
        // Таймаут задан на клиенте, здесь запрос его не переопределяет.
        let sent = http
            .get(&conf.url)
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await;
        let resp = match sent {
            Ok(resp) => resp,
            Err(e) => {
                // URL редиректа codeload несёт подписанный token — в текст
                // ошибки он не попадает (reqwest 0.12 печатает URL в Error).
                let kind = if e.is_timeout() {
                    RetryKind::Timeout
                } else {
                    RetryKind::Transport
                };
                let clean = e.without_url().to_string();
                if retry_allowed(kind, attempt, conf, started.elapsed()) {
                    retry_warn(attempt, kind, &clean);
                    tokio::time::sleep(conf.pause).await;
                    continue;
                }
                return Err(fetch_error(
                    "transport",
                    kind,
                    clean,
                    &conf.deadline,
                    started.elapsed(),
                ));
            }
        };
        let status = resp.status();
        let headers = resp.headers().clone();
        if let Some(fail) = crate::gherr::classify(status, &headers) {
            return Err(UsecaseError::Board(format!("wiki archive: {fail}")));
        }
        let kind = RetryKind::Status(status);
        if retry_allowed(kind, attempt, conf, started.elapsed()) {
            retry_warn(attempt, kind, "");
            tokio::time::sleep(conf.pause).await;
            continue;
        }
        if !status.is_success() {
            return Err(UsecaseError::Board(format!("wiki archive: HTTP {status}")));
        }
        // Обрыв тела после заголовка — тот же класс обрыва транспорта:
        // до успешной загрузки архива, ретрай уместен.
        match resp.bytes().await {
            Ok(bytes) => return Ok(bytes.to_vec()),
            Err(e) => {
                let kind = if e.is_timeout() {
                    RetryKind::Timeout
                } else {
                    RetryKind::Transport
                };
                let clean = e.without_url().to_string();
                if retry_allowed(kind, attempt, conf, started.elapsed()) {
                    retry_warn(attempt, kind, &clean);
                    tokio::time::sleep(conf.pause).await;
                    continue;
                }
                return Err(fetch_error(
                    "body",
                    kind,
                    clean,
                    &conf.deadline,
                    started.elapsed(),
                ));
            }
        }
    }
    Err(UsecaseError::Board(format!(
        "wiki archive: {} attempts exhausted",
        conf.attempts
    )))
}

/// Таймаут клиента — это тот же бюджет вызова: отказ обязан нести число и
/// событие дедлайна, а не текст reqwest «error decoding response body».
fn fetch_error(
    stage: &str,
    kind: RetryKind,
    detail: String,
    deadline: &Duration,
    elapsed: Duration,
) -> UsecaseError {
    if kind == RetryKind::Timeout {
        return deadline_error(deadline, elapsed);
    }
    UsecaseError::Board(format!("wiki archive {stage}: {detail}"))
}

fn retry_warn(attempt: u32, kind: RetryKind, error: &str) {
    tracing::warn!(
        event = "wiki.archive.retry",
        attempt,
        ?kind,
        error,
        "archive refused or broke before decoding; one short retry"
    );
}

/// Архив читается потоком; сжатое тело (~7.6 МБ) уже в памяти.
/// Позиция записи в итераторе — единственный доступный адрес отказа до
/// чтения пути; после `entry.path()` в сообщении есть сам путь/слаг.
fn decode_snapshot(
    body: &[u8],
    conf: &BulkCfg,
    started: Instant,
) -> UsecaseResult<(String, Vec<BulkDoc>)> {
    if started.elapsed() > conf.deadline {
        return Err(deadline_error(&conf.deadline, started.elapsed()));
    }
    let decoder = flate2::read::GzDecoder::new(body);
    let mut archive = tar::Archive::new(decoder);
    let entries = archive
        .entries()
        .map_err(|e| UsecaseError::Board(format!("wiki archive entries: {e}")))?;

    let mut sha: Option<String> = None;
    let mut docs: Vec<BulkDoc> = Vec::new();
    let mut text_bytes = 0usize;
    for (index, entry) in entries.enumerate() {
        if started.elapsed() > conf.deadline {
            return Err(deadline_error(&conf.deadline, started.elapsed()));
        }
        let mut entry = entry.map_err(|e| {
            UsecaseError::Board(format!(
                "wiki archive: failed to read archive entry #{index}: {e}"
            ))
        })?;
        let path = entry
            .path()
            .map_err(|e| UsecaseError::Board(format!("wiki archive path at #{index}: {e}")))?
            .to_string_lossy()
            .into_owned();
        // Служебная запись PAX: sha-префикса нет; живой архив хаба её несёт.
        if path == "pax_global_header" || path == "././@PaxHeader" {
            continue;
        }
        let entry_sha = sha_from_path(&path).map_err(UsecaseError::Board)?;
        match &sha {
            None => sha = Some(entry_sha),
            Some(known) if *known != entry_sha => {
                return Err(UsecaseError::Board(format!(
                    "wiki archive: mixed commit prefixes «{known}» and «{entry_sha}»"
                )));
            }
            Some(_) => {}
        }
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let root = path.split('/').next().unwrap_or_default().to_string();
        let Some(slug) = doc_slug_from_path(&path, &root) else {
            continue;
        };
        if docs.len() >= conf.docs_cap {
            tracing::warn!(
                event = "wiki.archive.cap",
                kind = "docs",
                cap = conf.docs_cap
            );
            return Err(UsecaseError::Board(format!(
                "wiki archive: docs cap {} exceeded at «{slug}»",
                conf.docs_cap
            )));
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).map_err(|e| {
            UsecaseError::Board(format!("wiki archive: failed to read «{slug}»: {e}"))
        })?;
        // То же декодирование, что у fetch_doc: байты → lossy UTF-8.
        let content = String::from_utf8_lossy(&bytes).into_owned();
        text_bytes = text_bytes.saturating_add(bytes.len());
        if text_bytes > conf.text_cap {
            tracing::warn!(
                event = "wiki.archive.cap",
                kind = "text",
                cap = conf.text_cap
            );
            return Err(UsecaseError::Board(format!(
                "wiki archive: text cap {} bytes exceeded at «{slug}»",
                conf.text_cap
            )));
        }
        docs.push(BulkDoc { slug, content });
    }
    // Обрыв gzip выпадает здесь же как Err из next(), а не как тихий конец.
    let sha = sha.ok_or_else(|| UsecaseError::Board("wiki archive: empty archive".into()))?;
    if docs.is_empty() {
        return Err(UsecaseError::Board(
            "wiki archive: no .md docs under docs/".into(),
        ));
    }
    if started.elapsed() > conf.deadline {
        return Err(deadline_error(&conf.deadline, started.elapsed()));
    }
    Ok((sha, docs))
}

fn deadline_error(deadline: &Duration, elapsed: Duration) -> UsecaseError {
    tracing::warn!(event = "wiki.archive.deadline", secs = deadline.as_secs());
    UsecaseError::Board(format!(
        "wiki archive: deadline {}s exceeded at {}ms",
        deadline.as_secs(),
        elapsed.as_millis()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "ba9fbdbf0123456789abcdef0123456789abcdef";

    /// Архив из памяти: тот же формат, что отдаёт GitHub, без сети (ADR-110).
    fn gz_tar(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        {
            let mut builder = tar::Builder::new(&mut gz);
            for (path, body) in entries {
                let mut header = tar::Header::new_gnu();
                header.set_size(body.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                builder
                    .append_data(&mut header, path, *body)
                    .expect("append");
            }
            builder.finish().expect("tar finish");
        }
        gz.finish().expect("gzip finish")
    }

    /// Запись PAX с длиной в префиксе: `<len> <field>=<value>\n`.
    fn pax_record(field: &str, value: &str) -> String {
        let payload = format!("{field}={value}\n");
        let mut len = format!("0 {payload}").len();
        loop {
            let next = format!("{len} {payload}").len();
            if next == len {
                break;
            }
            len = next;
        }
        format!("{len} {payload}")
    }

    /// Живой хаб несёт три носителя имени: короткий и средний ложатся в
    /// ustar `prefix`/`name`, очень длинный — в PAX `x` с `path=` и заглушкой
    /// `<sha1>.data`, служебная запись — одной записью типа `g`.
    fn gz_tar_github(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        {
            let mut builder = tar::Builder::new(&mut gz);
            for (path, body) in entries {
                if *path == "pax_global_header" {
                    let rec = pax_record("comment", "x");
                    let mut gh = tar::Header::new_ustar();
                    gh.set_size(rec.len() as u64);
                    gh.set_mode(0o644);
                    gh.set_entry_type(tar::EntryType::new(b'g'));
                    gh.set_cksum();
                    builder
                        .append_data(&mut gh, "pax_global_header", rec.as_bytes())
                        .expect("global pax");
                    continue;
                }
                if path.len() <= 255 {
                    // Короткие имена идут в ustar name, имена с точкой
                    // разбиения — в prefix/name; без неё крейт пишет GNU L
                    // (в живом архиве хаба такого носителя нет).
                    let mut fh = tar::Header::new_ustar();
                    fh.set_size(body.len() as u64);
                    fh.set_mode(0o644);
                    fh.set_entry_type(tar::EntryType::Regular);
                    fh.set_cksum();
                    builder
                        .append_data(&mut fh, path, *body)
                        .expect("ustar prefix/name");
                    continue;
                }
                let pax = pax_record("path", path);
                let mut ph = tar::Header::new_ustar();
                ph.set_size(pax.len() as u64);
                ph.set_mode(0o644);
                ph.set_entry_type(tar::EntryType::XHeader);
                ph.set_cksum();
                builder
                    .append_data(&mut ph, "././@PaxHeader", pax.as_bytes())
                    .expect("pax path");

                let stub = format!("{}.data", "a".repeat(40));
                let mut fh = tar::Header::new_ustar();
                fh.set_size(body.len() as u64);
                fh.set_mode(0o644);
                fh.set_entry_type(tar::EntryType::Regular);
                fh.set_cksum();
                builder.append_data(&mut fh, stub, *body).expect("file");
            }
            builder.finish().expect("tar finish");
        }
        gz.finish().expect("gzip finish")
    }

    fn cfg(docs_cap: usize, text_cap: usize) -> BulkCfg {
        BulkCfg {
            url: tarball_url("repo", "main"),
            deadline: Duration::from_secs(30),
            pause: Duration::from_millis(1),
            attempts: 1,
            docs_cap,
            text_cap,
        }
    }

    fn err_text(res: UsecaseResult<(String, Vec<BulkDoc>)>) -> String {
        res.expect_err("отказ").to_string()
    }

    #[test]
    fn snapshot_keeps_github_pax_names_and_three_live_paths() {
        let root = format!("yurvon-screamo-uwuwu-hub-{SHA}");
        let long =
            "Experience/Длинный путь с \"кавычкой\" и \\ обратной косой/длинное имя файла.md";
        let live = [
            "Experience/dotnet/.NET Regex — \\b Word Boundary Works Only for ASCII.md",
            "Experience/llm-local/d3 (vLLM Semantic Router, Ollama∕v1∕systemone) как предрелизный \"мануа.md",
            "Projects/uwuwu/ADR/ADR-024: Триаж — стирт ТГ-сообщений в активный ход через нативный delivery:\"steer\", инкрементальная доставка ответов.md",
        ];
        let expected: Vec<String> = std::iter::once(long)
            .chain(live)
            .map(|p| p.strip_suffix(".md").expect(".md").to_string())
            .chain(std::iter::once("Projects/uwuwu/ADR".to_string()))
            .collect();
        let mut entries: Vec<(String, &[u8])> = vec![
            ("pax_global_header".into(), b""),
            (format!("{root}/docs/Projects/uwuwu/ADR.md"), b"env:false\n"),
            (format!("{root}/docs/a.txt"), b"env:false\n"),
            (format!("{root}/LICENSE"), b"env:false\n"),
        ];
        for path in std::iter::once(long).chain(live) {
            entries.push((format!("{root}/docs/{path}"), b"env:false\n"));
        }
        let refs: Vec<(&str, &[u8])> = entries.iter().map(|(p, b)| (p.as_str(), *b)).collect();
        let bytes = gz_tar_github(&refs);
        let (sha, docs) =
            decode_snapshot(&bytes, &cfg(100, 1_000_000), Instant::now()).expect("полный снимок");
        assert_eq!(sha, SHA);
        assert_eq!(docs.len(), 5, "служебная запись и не-.md пропущены");
        for slug in expected {
            assert!(docs.iter().any(|d| d.slug == slug), "потерян слаг {slug}");
        }
    }

    #[test]
    fn timeout_refusal_names_the_deadline_instead_of_a_decode_error() {
        let timeout = fetch_error(
            "body",
            RetryKind::Timeout,
            "error decoding response body".into(),
            &Duration::from_secs(30),
            Duration::from_millis(30_012),
        );
        assert_eq!(
            timeout.to_string(),
            "board: wiki archive: deadline 30s exceeded at 30012ms"
        );
        let broken = fetch_error(
            "body",
            RetryKind::Transport,
            "connection reset".into(),
            &Duration::from_secs(30),
            Duration::from_millis(1_000),
        );
        assert!(broken
            .to_string()
            .contains("wiki archive body: connection reset"));
    }

    #[test]
    fn truncation_inside_gzip_data_is_a_refusal_without_partial_docs() {
        let root = format!("yurvon-screamo-uwuwu-hub-{SHA}");
        let body = "env:false\n".repeat(20_000);
        let bytes = gz_tar(&[(
            &format!("{root}/docs/Projects/uwuwu/Big.md"),
            body.as_bytes(),
        )]);
        let cut = bytes.len() / 2;
        let msg = err_text(decode_snapshot(
            &bytes[..cut],
            &cfg(100, 10_000_000),
            Instant::now(),
        ));
        assert!(msg.contains("wiki archive"), "{msg}");
    }

    #[test]
    fn html_and_empty_bodies_are_refusals() {
        let html = b"<html><body>rate limit</body></html>";
        assert!(
            err_text(decode_snapshot(html, &cfg(100, 1000), Instant::now()))
                .contains("wiki archive")
        );
        assert!(
            err_text(decode_snapshot(b"", &cfg(100, 1000), Instant::now()))
                .contains("wiki archive")
        );
    }

    #[test]
    fn archive_without_md_docs_under_docs_is_a_refusal() {
        let root = format!("yurvon-screamo-uwuwu-hub-{SHA}");
        let bytes = gz_tar(&[(&format!("{root}/LICENSE"), b"mit")]);
        let msg = err_text(decode_snapshot(&bytes, &cfg(100, 1000), Instant::now()));
        assert!(msg.contains("no .md docs under docs/"), "{msg}");
    }

    #[test]
    fn mixed_commit_prefixes_are_a_refusal() {
        let other = "0000000000000000000000000000000000000000";
        let bytes = gz_tar(&[
            (&format!("yurvon-screamo-uwuwu-hub-{SHA}/docs/A.md"), b"x"),
            (&format!("yurvon-screamo-uwuwu-hub-{other}/docs/B.md"), b"y"),
        ]);
        let msg = err_text(decode_snapshot(&bytes, &cfg(100, 1000), Instant::now()));
        assert!(msg.contains("mixed commit prefixes"), "{msg}");
    }

    #[test]
    fn docs_cap_and_text_cap_refuse_before_a_partial_answer() {
        let root = format!("yurvon-screamo-uwuwu-hub-{SHA}");
        let bytes = gz_tar(&[
            (&format!("{root}/docs/Projects/uwuwu/A.md"), b"contents"),
            (&format!("{root}/docs/Projects/uwuwu/B.md"), b"contents"),
        ]);
        let docs_err = err_text(decode_snapshot(&bytes, &cfg(1, 1000), Instant::now()));
        assert!(docs_err.contains("docs cap 1 exceeded"), "{docs_err}");
        let text_err = err_text(decode_snapshot(&bytes, &cfg(100, 10), Instant::now()));
        assert!(
            text_err.contains("text cap 10 bytes exceeded"),
            "{text_err}"
        );
    }

    #[test]
    fn url_is_one_rest_call() {
        assert_eq!(
            tarball_url("yurvon-screamo/uwuwu-hub", "main"),
            "https://api.github.com/repos/yurvon-screamo/uwuwu-hub/tarball/main"
        );
    }

    #[test]
    fn retry_predicate_covers_only_502_504_and_broken_transport() {
        // 403, 429 и 404 — не ретрай; 502/504 и обрыв без статуса — ретрай.
        for code in [200u16, 403, 404, 429, 500, 503] {
            let s = StatusCode::from_u16(code).expect("valid status");
            assert!(!should_retry(RetryKind::Status(s)), "{code} must not retry");
        }
        for code in [502u16, 504] {
            let s = StatusCode::from_u16(code).expect("valid status");
            assert!(should_retry(RetryKind::Status(s)), "{code} must retry");
        }
        assert!(should_retry(RetryKind::Transport));
        assert!(!should_retry(RetryKind::Timeout));
    }

    #[test]
    fn retry_needs_budget_for_pause_after_a_timeout_is_excluded() {
        let mut conf = cfg(100, 1000);
        conf.attempts = 2;
        assert!(retry_allowed(
            RetryKind::Transport,
            1,
            &conf,
            Duration::from_secs(1)
        ));
        // Осталось меньше паузы — повтора нет, лог обещать его не должен.
        assert!(!retry_allowed(
            RetryKind::Transport,
            1,
            &conf,
            Duration::from_millis(29_999)
        ));
        assert!(!retry_allowed(
            RetryKind::Timeout,
            1,
            &conf,
            Duration::from_secs(1)
        ));
        assert!(!retry_allowed(
            RetryKind::Status(StatusCode::BAD_GATEWAY),
            2,
            &conf,
            Duration::from_secs(1)
        ));
    }

    #[test]
    fn sha_is_the_last_40_hex_of_the_archive_root() {
        let path = format!("yurvon-screamo-uwuwu-hub-{SHA}/docs/Projects/uwuwu/README.md");
        assert_eq!(sha_from_path(&path).as_deref(), Ok(SHA));
        assert!(sha_from_path("missing-root/docs/a.md").is_err());
        assert!(sha_from_path(&format!("root-{}/docs/a.md", "z".repeat(40))).is_err());
    }

    #[test]
    fn only_regular_md_under_docs_become_slugs() {
        let root = format!("yurvon-screamo-uwuwu-hub-{SHA}");
        assert_eq!(
            doc_slug_from_path(&format!("{root}/docs/Projects/uwuwu/ADR.md"), &root).as_deref(),
            Some("Projects/uwuwu/ADR")
        );
        assert_eq!(
            doc_slug_from_path(&format!("{root}/docs/Experience/../README.md"), &root).as_deref(),
            Some("Experience/README")
        );
        assert_eq!(
            doc_slug_from_path(&format!("{root}/docs/a.txt"), &root),
            None
        );
        assert_eq!(doc_slug_from_path(&format!("{root}/LICENSE"), &root), None);
    }
}
