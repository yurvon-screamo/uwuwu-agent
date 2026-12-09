//! Серверное чтение вики одним GET tarball коммита (uwuwu#2053).
//!
//! Один запрос на вызов, sha из префикса архива, codeload-редирект идёт
//! внутри reqwest. Никаких HTTP-моков (ADR-110): здесь живут только
//! чистые функции построения URL/отбора/predicate повтора и адаптер,
//! проверяемый живым `#[ignore]`-тестом.

use reqwest::StatusCode;
use std::io::Read;
use std::time::{Duration, Instant};
use uwuwu_usecase::runtime_cfg::github as cfg;
use uwuwu_usecase::{sanitize_slug, BulkDoc, UsecaseError, UsecaseResult};

/// Все рабочие числа приходят из `[github]` config.toml (uwuwu#1726).
struct BulkCfg {
    url: String,
    timeout: Duration,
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
            timeout: Duration::from_secs(cfg::docs_grep_timeout_secs()),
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

/// Повтор — только на быстрый отказ транспорта/short-lived 5xx.
/// 403/429 классифицируются `gherr` до этого и никогда не ретраятся;
/// ошибка разбора архива тоже не ретраится (отказ без частичного ответа).
pub(crate) fn should_retry(status: Option<StatusCode>) -> bool {
    match status {
        None => true,
        Some(s) => matches!(s.as_u16(), 502 | 504),
    }
}

/// Sha — последние 40 hex-знаков первого компонента пути архива.
pub(crate) fn sha_from_path(path: &str) -> Result<String, String> {
    let first = path.split('/').next().unwrap_or_default();
    let tail = first
        .get(first.len().saturating_sub(40)..)
        .unwrap_or_default();
    if first.len() <= 40 || !uwuwu_usecase::docs_grep::is_sha40(tail) {
        return Err(format!("tarball prefix «{first}» has no 40-hex sha tail"));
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
        let sent = http
            .get(&conf.url)
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .timeout(conf.timeout)
            .send()
            .await;
        let resp = match sent {
            Ok(resp) => resp,
            Err(e) => {
                // URL редиректа codeload несёт подписанный token — в текст
                // ошибки он не попадает (reqwest 0.12 печатает URL в Error).
                let clean = e.without_url().to_string();
                if should_retry(None) && attempt < conf.attempts {
                    retry_warn(attempt, None, &clean);
                    tokio::time::sleep(conf.pause).await;
                    continue;
                }
                return Err(UsecaseError::Board(format!(
                    "wiki tarball transport: {clean}"
                )));
            }
        };
        let status = resp.status();
        let headers = resp.headers().clone();
        if let Some(fail) = crate::gherr::classify(status, &headers) {
            return Err(UsecaseError::Board(format!("wiki tarball: {fail}")));
        }
        if should_retry(Some(status)) && attempt < conf.attempts {
            retry_warn(attempt, Some(status), "");
            tokio::time::sleep(conf.pause).await;
            continue;
        }
        if !status.is_success() {
            return Err(UsecaseError::Board(format!("wiki tarball: HTTP {status}")));
        }
        // Обрыв тела после заголовка — тот же класс обрыва транспорта:
        // до успешной загрузки архива, ретрай уместен.
        match resp.bytes().await {
            Ok(bytes) => return Ok(bytes.to_vec()),
            Err(e) => {
                let clean = e.without_url().to_string();
                if attempt < conf.attempts {
                    retry_warn(attempt, None, &clean);
                    tokio::time::sleep(conf.pause).await;
                    continue;
                }
                return Err(UsecaseError::Board(format!("wiki tarball body: {clean}")));
            }
        }
    }
    Err(UsecaseError::Board(format!(
        "wiki tarball: {} attempts exhausted",
        conf.attempts
    )))
}

fn retry_warn(attempt: u32, status: Option<StatusCode>, error: &str) {
    tracing::warn!(
        event = "wiki.bulk.retry",
        attempt,
        ?status,
        error,
        "tarball refused or broke before decoding; one short retry"
    );
}

/// Архив читается потоком; сжатое тело (~7.6 МБ) уже в памяти.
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
        .map_err(|e| UsecaseError::Board(format!("wiki tarball entries: {e}")))?;

    let mut sha: Option<String> = None;
    let mut docs: Vec<BulkDoc> = Vec::new();
    let mut text_bytes = 0usize;
    for entry in entries {
        if started.elapsed() > conf.deadline {
            return Err(deadline_error(&conf.deadline, started.elapsed()));
        }
        let mut entry = entry.map_err(|e| {
            UsecaseError::Board(format!(
                "wiki tarball: failed to read an archive entry: {e}"
            ))
        })?;
        let path = entry
            .path()
            .map_err(|e| UsecaseError::Board(format!("wiki tarball path: {e}")))?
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
                    "wiki tarball: mixed commit prefixes «{known}» and «{entry_sha}»"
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
            tracing::warn!(event = "wiki.bulk.cap", kind = "docs", cap = conf.docs_cap);
            return Err(UsecaseError::Board(format!(
                "wiki tarball: docs cap {} exceeded",
                conf.docs_cap
            )));
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).map_err(|e| {
            UsecaseError::Board(format!("wiki tarball: failed to read «{slug}»: {e}"))
        })?;
        // То же декодирование, что у fetch_doc: байты → lossy UTF-8.
        let content = String::from_utf8_lossy(&bytes).into_owned();
        text_bytes = text_bytes.saturating_add(bytes.len());
        if text_bytes > conf.text_cap {
            tracing::warn!(event = "wiki.bulk.cap", kind = "text", cap = conf.text_cap);
            return Err(UsecaseError::Board(format!(
                "wiki tarball: text cap {} bytes exceeded",
                conf.text_cap
            )));
        }
        docs.push(BulkDoc { slug, content });
    }
    // Обрыв gzip выпадает здесь же как Err из next(), а не как тихий конец.
    let sha = sha.ok_or_else(|| UsecaseError::Board("wiki tarball: empty archive".into()))?;
    if docs.is_empty() {
        return Err(UsecaseError::Board(
            "wiki tarball: no .md docs under docs/".into(),
        ));
    }
    if started.elapsed() > conf.deadline {
        return Err(deadline_error(&conf.deadline, started.elapsed()));
    }
    Ok((sha, docs))
}

fn deadline_error(deadline: &Duration, elapsed: Duration) -> UsecaseError {
    tracing::warn!(event = "wiki.bulk.deadline", secs = deadline.as_secs());
    UsecaseError::Board(format!(
        "wiki tarball: deadline {}s exceeded at {}ms",
        deadline.as_secs(),
        elapsed.as_millis()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_is_one_rest_call() {
        assert_eq!(
            tarball_url("yurvon-screamo/uwuwu-hub", "main"),
            "https://api.github.com/repos/yurvon-screamo/uwuwu-hub/tarball/main"
        );
    }

    #[test]
    fn retry_predicate_excludes_rate_limits_and_parse_errors() {
        // 403, 429 и 404 — не ретрай; 502/504 и обрыв без статуса — ретрай.
        for code in [200u16, 403, 404, 429, 500, 503] {
            let s = StatusCode::from_u16(code).expect("valid status");
            assert!(!should_retry(Some(s)), "{code} must not retry");
        }
        for code in [502u16, 504] {
            let s = StatusCode::from_u16(code).expect("valid status");
            assert!(should_retry(Some(s)), "{code} must retry");
        }
        assert!(should_retry(None));
    }

    #[test]
    fn sha_is_the_last_40_hex_of_the_archive_root() {
        let sha = "ba9fbdbf0123456789abcdef0123456789abcdef";
        let path = format!("yurvon-screamo-uwuwu-hub-{sha}/docs/Projects/uwuwu/README.md");
        assert_eq!(sha_from_path(&path).as_deref(), Ok(sha));
        assert!(sha_from_path("missing-root/docs/a.md").is_err());
        assert!(sha_from_path(&format!("root-{}/docs/a.md", "z".repeat(40))).is_err());
    }

    #[test]
    fn only_regular_md_under_docs_become_slugs() {
        let sha = "ba9fbdbf0123456789abcdef0123456789abcdef";
        let root = format!("yurvon-screamo-uwuwu-hub-{sha}");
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
