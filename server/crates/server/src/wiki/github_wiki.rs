//! Вики-репозиторий поверх GitHub (реализация WikiRepo):
//! чтение дока — Contents API, листинг — git trees (recursive),
//! дерево кэшируется в памяти с TTL (листинги идут часто, дерево одно).

use async_trait::async_trait;
use serde_json::Value;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use uwuwu_usecase::{BulkDoc, DocDeleteCommit, DocSnapshot, WikiRepo};
use uwuwu_usecase::{UsecaseError, UsecaseResult};

pub struct GitHubWiki {
    repo: String,
    branch: String,
    token: String,
    http: reqwest::Client,
    /// Отдельный клиент для tarball (#2053): короткий таймаут на запрос,
    /// обычный `http` не тронут, чтобы не сломать Contents API.
    grep_http: reqwest::Client,
    tree_cache: Mutex<Option<(Instant, Vec<String>)>>,
    #[allow(clippy::type_complexity)]
    shas_cache: Mutex<Option<(Instant, Vec<(String, String)>)>>,
    ttl: Duration,
    writer: Option<std::sync::Arc<crate::wiki::gitwiki::GitWikiWriter>>,
}

impl GitHubWiki {
    pub fn with_writer(
        repo: String,
        branch: String,
        token: String,
        writer: Option<std::sync::Arc<crate::wiki::gitwiki::GitWikiWriter>>,
    ) -> Self {
        Self {
            writer,
            repo,
            branch,
            token,
            http: reqwest::Client::builder()
                .user_agent(concat!("uwuwu-server/", env!("CARGO_PKG_VERSION")))
                .build()
                .expect("reqwest client"),
            grep_http: reqwest::Client::builder()
                .user_agent(concat!("uwuwu-server/", env!("CARGO_PKG_VERSION")))
                .timeout(Duration::from_secs(
                    uwuwu_usecase::runtime_cfg::github::docs_grep_timeout_secs(),
                ))
                .build()
                .expect("reqwest tarball client"),
            tree_cache: Mutex::new(None),
            shas_cache: Mutex::new(None),
            ttl: Duration::from_secs(uwuwu_usecase::runtime_cfg::github::wiki_cache_ttl_secs()),
        }
    }

    async fn get(&self, path: &str) -> UsecaseResult<(reqwest::StatusCode, Value)> {
        let resp = self
            .http
            .get(format!("https://api.github.com{path}"))
            .bearer_auth(&self.token)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
            .map_err(|e| UsecaseError::Board(format!("wiki transport {path}: {e}")))?;
        let status = resp.status();
        let headers = resp.headers().clone();
        let text = resp
            .text()
            .await
            .map_err(|e| UsecaseError::Board(format!("wiki body {path}: {e}")))?;
        if let Some(fail) = crate::gherr::classify(status, &headers) {
            return Err(UsecaseError::Board(format!("wiki {path}: {fail}")));
        }
        let value = if text.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or(Value::Null)
        };
        Ok((status, value))
    }

    /// Полное дерево docs/**/*.md (кэш с TTL).
    async fn shas_cache(&self) -> UsecaseResult<Vec<(String, String)>> {
        {
            let guard = self.shas_cache.lock().expect("shas lock");
            if let Some((at, tree)) = guard.as_ref() {
                if at.elapsed() < self.ttl {
                    return Ok(tree.clone());
                }
            }
        }
        let (status, body) = self
            .get(&format!(
                "/repos/{}/git/trees/{}?recursive=1",
                self.repo, self.branch
            ))
            .await?;
        if !status.is_success() {
            return Err(UsecaseError::Board(format!(
                "wiki tree {}: HTTP {status}",
                self.branch
            )));
        }
        let entries = tree_entries(&body, "shas_cache")?;
        let list: Vec<(String, String)> = entries
            .iter()
            .filter_map(|e| {
                let path = e["path"].as_str()?;
                let sha = e["sha"].as_str()?;
                let ok = e["type"].as_str()? == "blob"
                    && path.ends_with(".md")
                    && path.starts_with("docs/");
                ok.then(|| {
                    (
                        path.trim_start_matches("docs/")
                            .trim_end_matches(".md")
                            .to_string(),
                        sha.to_string(),
                    )
                })
            })
            .collect();
        *self.shas_cache.lock().expect("shas lock") = Some((Instant::now(), list.clone()));
        Ok(list)
    }

    /// Состав и sha дерева меняются вместе с любой мутацией вики.
    fn invalidate_caches(&self) {
        *self.tree_cache.lock().expect("tree lock") = None;
        *self.shas_cache.lock().expect("shas lock") = None;
    }

    /// Одно чтение Contents с witness на miss-пути (#1653): текст и SHA
    /// приходят из одного ответа, чтобы квитанция удаления не врала.
    async fn fetch_doc(&self, slug: &str) -> UsecaseResult<Option<DocSnapshot>> {
        if slug.is_empty() {
            return Ok(None);
        }
        let path = format!("docs/{slug}.md");
        let (status, body) = self
            .get(&format!(
                "/repos/{}/contents/{}",
                self.repo,
                encode_path(&path)
            ))
            .await?;
        if status.as_u16() == 404 {
            return crate::wiki::witness::TreeWitness {
                http: &self.http,
                token: &self.token,
                repo: &self.repo,
                branch: &self.branch,
            }
            .read_with_sha(&path)
            .await;
        }
        if !status.is_success() {
            return Err(UsecaseError::Board(format!("read «{slug}»: HTTP {status}")));
        }
        let b64 = body["content"]
            .as_str()
            .unwrap_or_default()
            .replace('\n', "");
        let bytes = crate::wiki::gitwiki::base64_std(&b64)
            .ok_or_else(|| UsecaseError::Board(format!("read «{slug}»: base64")))?;
        Ok(Some(DocSnapshot {
            content: String::from_utf8_lossy(&bytes).into_owned(),
            blob_sha: body["sha"].as_str().unwrap_or_default().to_string(),
        }))
    }

    async fn docs_tree(&self) -> UsecaseResult<Vec<String>> {
        {
            let guard = self.tree_cache.lock().expect("tree lock");
            if let Some((at, tree)) = guard.as_ref() {
                if at.elapsed() < self.ttl {
                    return Ok(tree.clone());
                }
            }
        }
        let (status, body) = self
            .get(&format!(
                "/repos/{}/git/trees/{}?recursive=1",
                self.repo, self.branch
            ))
            .await?;
        if !status.is_success() {
            return Err(UsecaseError::Board(format!(
                "wiki tree {}: HTTP {status}",
                self.branch
            )));
        }
        let entries = tree_entries(&body, "docs_tree")?;
        let tree: Vec<String> = entries
            .iter()
            .filter_map(|e| {
                let path = e["path"].as_str()?;
                let is_blob = e["type"].as_str()? == "blob";
                let is_md = path.ends_with(".md");
                (is_blob && is_md && path.starts_with("docs/")).then(|| {
                    path.trim_start_matches("docs/")
                        .trim_end_matches(".md")
                        .to_string()
                })
            })
            .collect();
        *self.tree_cache.lock().expect("tree lock") = Some((Instant::now(), tree.clone()));
        Ok(tree)
    }
}

#[async_trait]
impl WikiRepo for GitHubWiki {
    async fn read_doc(&self, slug: &str) -> UsecaseResult<Option<String>> {
        Ok(self.fetch_doc(slug).await?.map(|doc| doc.content))
    }

    /// Один GET tarball одного коммита (#2053). Префикс — подсказка
    /// адаптеру; отбор по сегментам делает юзкейс, чтобы префикс без
    /// совпадений оставался честным нулём, а пустой архив — отказом.
    async fn read_docs(&self, prefix: &str) -> UsecaseResult<(String, Vec<BulkDoc>)> {
        tracing::debug!(event = "wiki.bulk.read", prefix, "tarball snapshot");
        super::tarball_grep::fetch_snapshot(&self.grep_http, &self.token, &self.repo, &self.branch)
            .await
    }

    async fn read_doc_with_sha(&self, slug: &str) -> UsecaseResult<Option<DocSnapshot>> {
        let Some(doc) = self.fetch_doc(slug).await? else {
            return Ok(None);
        };
        if doc.blob_sha.is_empty() {
            return Err(UsecaseError::Board(format!(
                "read «{slug}»: no live blob sha in the response"
            )));
        }
        Ok(Some(doc))
    }

    async fn read_doc_snapshot(&self, slug: &str) -> UsecaseResult<Option<DocSnapshot>> {
        self.read_doc_with_sha(slug).await
    }

    async fn delete_doc(
        &self,
        slug: &str,
        old_blob_sha: &str,
        message: &str,
    ) -> UsecaseResult<DocDeleteCommit> {
        let Some(w) = &self.writer else {
            return Err(UsecaseError::Board("wiki delete is not configured".into()));
        };
        let commit = w
            .delete_file(&format!("docs/{slug}.md"), old_blob_sha, message)
            .await?;
        // И состав, и sha должны обновиться сразу: семантик-синк сверяет
        // doc_shas, а list_docs держит отдельный кэш того же дерева.
        self.invalidate_caches();
        Ok(commit)
    }

    async fn list_docs(&self, prefix: &str) -> UsecaseResult<Vec<String>> {
        let tree = self.docs_tree().await?;
        let norm = prefix.trim_matches('/');
        Ok(tree
            .into_iter()
            .filter(|p| norm.is_empty() || p.starts_with(&format!("{norm}/")) || p == norm)
            .collect())
    }

    async fn doc_shas(&self) -> UsecaseResult<Vec<(String, String)>> {
        // то же дерево, но с sha: docs_tree кеширует слаги — sha берём
        // отдельным проходом (кеш общий по HTTP-ответу недоступен,
        // держим собственный короткоживущий кеш)
        self.shas_cache().await
    }

    async fn write_doc(&self, slug: &str, content: &str, message: &str) -> UsecaseResult<()> {
        let Some(w) = &self.writer else {
            return Err(UsecaseError::Board("wiki write is not configured".into()));
        };
        self.invalidate_caches();
        w.commit_file(&format!("docs/{slug}.md"), content, message)
            .await
    }

    async fn write_doc_checked(
        &self,
        slug: &str,
        content: &str,
        message: &str,
        expected_sha: Option<&str>,
    ) -> UsecaseResult<()> {
        let Some(w) = &self.writer else {
            return Err(UsecaseError::Board("wiki write is not configured".into()));
        };
        self.invalidate_caches();
        let path = format!("docs/{slug}.md");
        match expected_sha {
            Some(sha) => w.commit_file_checked(&path, content, message, sha).await,
            None => w.commit_file(&path, content, message).await,
        }
    }

    async fn append_doc(
        &self,
        slug: &str,
        line: &str,
        message: &str,
        now: &str,
    ) -> UsecaseResult<uwuwu_usecase::AppendOutcome> {
        let Some(w) = &self.writer else {
            return Err(UsecaseError::Board("wiki write is not configured".into()));
        };
        w.append_line(&format!("docs/{slug}.md"), line, message, now)
            .await
    }
}

/// Дерево в ответе 200 обязано быть массивом (#1714, L-4): отсутствие
/// `tree` — деградация листинга, а не пустое дерево. Ошибка не кэшируется,
/// событие с именем и причиной уходит в логи.
fn tree_entries<'a>(body: &'a Value, kind: &str) -> UsecaseResult<&'a [Value]> {
    match body["tree"].as_array() {
        Some(entries) => Ok(entries.as_slice()),
        None => {
            tracing::warn!(
                event = "wiki.tree.invalid",
                kind,
                "response has no tree array — listing is unavailable"
            );
            Err(UsecaseError::Board(format!(
                "wiki {kind}: response has no tree array"
            )))
        }
    }
}

/// Путь в URL: пробелы и не-ascii — percent-encoding (без новой зависимости:
/// кодируруем всё вне безопасного множества).
// pub(crate) — реюз в asset_store для raw-ссылок ассетов ботов (#1171)
pub(crate) fn encode_path(path: &str) -> String {
    let mut out = String::new();
    for b in path.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'/' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tree_entries_rejects_response_without_tree_array() {
        for body in [json!({}), json!({"tree": "not-an-array"}), Value::Null] {
            let error = tree_entries(&body, "docs_tree").expect_err("массива нет");
            assert!(matches!(error, UsecaseError::Board(_)), "{error}");
            assert!(error.to_string().contains("no tree array"), "{error}");
        }
    }

    #[test]
    fn tree_entries_accepts_genuinely_empty_tree() {
        assert!(tree_entries(&json!({"tree": []}), "shas_cache").is_ok());
    }

    #[test]
    fn mutation_invalidates_both_tree_and_sha_caches() {
        let wiki = GitHubWiki::with_writer("o/r".into(), "main".into(), "token".into(), None);
        *wiki.tree_cache.lock().expect("tree") = Some((Instant::now(), vec!["a".into()]));
        *wiki.shas_cache.lock().expect("shas") =
            Some((Instant::now(), vec![("a".into(), "sha".into())]));

        wiki.invalidate_caches();

        assert!(wiki.tree_cache.lock().expect("tree").is_none());
        assert!(wiki.shas_cache.lock().expect("shas").is_none());
    }

    #[test]
    fn encodes_spaces_and_unicode() {
        assert!(encode_path("docs/Projects/uwuwu/Домены.md").contains('%'));
        assert_eq!(encode_path("docs/a/b.md"), "docs/a/b.md");
    }

    // --- живые пробы (#[ignore]: GH_TOKEN + сеть, read-only) ---

    #[tokio::test]
    #[ignore] // живой прогон: GH_TOKEN + сеть к api.github.com (read-only, #1385)
    async fn docs_ls_live_hub_marks_file_dir_collisions() {
        let token = std::env::var("GH_TOKEN").expect("GH_TOKEN");
        let wiki = std::sync::Arc::new(GitHubWiki::with_writer(
            "yurvon-screamo/uwuwu-hub".into(),
            "main".into(),
            token,
            None,
        ));
        let view = uwuwu_usecase::DocsView::new(wiki);
        let out = view.list("Projects/uwuwu").await.expect("живой листинг");
        // Живая пара «ADR.md + ADR/» в Projects/uwuwu: строка ADR обязана
        // различимо помечать оба носителя — тихая слепота устранена
        let adr = out
            .iter()
            .find(|l| l.starts_with("Projects/uwuwu/ADR (ambiguous:"))
            .expect("строка ADR с пометкой коллизии в живом листинге");
        assert!(
            adr.contains("file «Projects/uwuwu/ADR.md» + folder «Projects/uwuwu/ADR/»"),
            "оба носителя названы: {adr}"
        );
        // Дети папки без изменений; неколлизионный файл без пометки
        assert!(
            out.iter()
                .any(|l| l.starts_with("Projects/uwuwu/ADR/ADR-001")),
            "дети папки на месте"
        );
        assert!(
            out.iter().any(|l| l == "Projects/uwuwu/README"),
            "неколлизионный файл — голый слаг без пометки"
        );
    }

    /// Живая проба снимка (#2053): один tarball, sha из префикса, все
    /// слаги — под запрошенным префиксом. Команда:
    /// `cargo test -p uwuwu-server docs_grep_live_tarball_snapshot -- --ignored`.
    #[tokio::test]
    #[ignore] // GH_TOKEN + сеть; read-only
    async fn docs_grep_live_tarball_snapshot() {
        let token = std::env::var("GH_TOKEN").expect("GH_TOKEN");
        let wiki = GitHubWiki::with_writer(
            "yurvon-screamo/uwuwu-hub".into(),
            "main".into(),
            token,
            None,
        );
        let (sha, docs) = wiki
            .read_docs("Projects/uwuwu")
            .await
            .expect("живой снимок tarball");
        assert_eq!(sha.len(), 40, "sha из префикса архива: {sha}");
        assert!(sha.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(!docs.is_empty(), "живой архив несёт доки");
        // Адаптер отдаёт полный снимок: отбор по сегментам — задача
        // юзкейса, иначе префикс без совпадений не отличим от пустого архива.
        assert!(
            docs.iter()
                .any(|d| d.slug == "Projects/uwuwu" || d.slug.starts_with("Projects/uwuwu/")),
            "снимок несёт доки запрошенного префикса"
        );
        assert!(
            docs.iter()
                .all(|d| !d.slug.starts_with("docs/") && !d.slug.ends_with(".md")),
            "слаги нормализованы"
        );
        assert!(
            docs.iter().any(|d| d.content.contains("env:false")),
            "контрольная строка гейта #2023 жива"
        );
    }
}
