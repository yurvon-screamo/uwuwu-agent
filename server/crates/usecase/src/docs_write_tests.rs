//! Пины общего пути записи (#2414): MCP-семантика FromSnapshot и
//! UI-семантика ожидаемого sha/absence на одном in-memory носителе.
use super::*;
use crate::{DocSnapshot, UsecaseResult};
use std::collections::HashMap;
use std::sync::Mutex;
struct MemoryWiki {
    docs: Mutex<HashMap<String, (String, String)>>,
    writes: Mutex<Vec<(String, String, Option<String>)>>,
    fail_list: std::sync::atomic::AtomicBool,
    fail_read: std::sync::atomic::AtomicBool,
}
impl MemoryWiki {
    fn seeded() -> Self {
        let mut docs = HashMap::new();
        docs.insert(
            "Projects/uwuwu/Guide".to_string(),
            (
                "---\ntitle: Старое\ncustom: keep\ndate: D\nlastmod: L\n---\n\nтело\n".to_string(),
                "sha-1".to_string(),
            ),
        );
        Self {
            docs: Mutex::new(docs),
            writes: Mutex::new(Vec::new()),
            fail_list: std::sync::atomic::AtomicBool::new(false),
            fail_read: std::sync::atomic::AtomicBool::new(false),
        }
    }
    fn content(&self, slug: &str) -> Option<String> {
        self.docs
            .lock()
            .expect("docs")
            .get(slug)
            .map(|d| d.0.clone())
    }
}
#[async_trait::async_trait]
impl WikiRepo for MemoryWiki {
    async fn read_doc(&self, slug: &str) -> UsecaseResult<Option<String>> {
        Ok(self.content(slug))
    }
    async fn read_doc_snapshot(&self, slug: &str) -> UsecaseResult<Option<DocSnapshot>> {
        if self.fail_read.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(crate::UsecaseError::Board("read down".into()));
        }
        Ok(self
            .docs
            .lock()
            .expect("docs")
            .get(slug)
            .map(|(c, s)| DocSnapshot {
                content: c.clone(),
                blob_sha: s.clone(),
            }))
    }
    async fn list_docs(&self, prefix: &str) -> UsecaseResult<Vec<String>> {
        if self.fail_list.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(crate::UsecaseError::Board("tree down".into()));
        }
        Ok(self
            .docs
            .lock()
            .expect("docs")
            .keys()
            .filter(|s| {
                prefix.is_empty() || s.as_str() == prefix || s.starts_with(&format!("{prefix}/"))
            })
            .cloned()
            .collect())
    }
    async fn doc_shas(&self) -> UsecaseResult<Vec<(String, String)>> {
        Ok(self
            .docs
            .lock()
            .expect("docs")
            .iter()
            .map(|(s, (_, sh))| (s.clone(), sh.clone()))
            .collect())
    }
    async fn write_doc_checked(
        &self,
        slug: &str,
        content: &str,
        _message: &str,
        expected_sha: Option<&str>,
    ) -> UsecaseResult<()> {
        self.writes.lock().expect("writes").push((
            slug.to_string(),
            content.to_string(),
            expected_sha.map(str::to_string),
        ));
        self.docs
            .lock()
            .expect("docs")
            .insert(slug.to_string(), (content.to_string(), "sha-2".to_string()));
        Ok(())
    }
    async fn write_doc(&self, slug: &str, content: &str, _m: &str) -> UsecaseResult<()> {
        self.write_doc_checked(slug, content, _m, None).await
    }
    async fn append_doc(
        &self,
        _slug: &str,
        _line: &str,
        _message: &str,
        _now: &str,
    ) -> UsecaseResult<crate::AppendOutcome> {
        Ok(crate::AppendOutcome {
            lines: 0,
            fm: crate::fm_guard::AppendFm::NoHeader,
        })
    }
}
fn request(slug: &str, content: &str, expected: ExpectedSha) -> WriteRequest {
    WriteRequest {
        slug: slug.to_string(),
        content: content.to_string(),
        message: format!("write: {slug}"),
        expected,
    }
}
#[tokio::test]
async fn snapshot_semantics_carry_fm_and_use_snapshot_sha() {
    let wiki = Arc::new(MemoryWiki::seeded());
    let uc = DocsWriteUseCase::new(wiki.clone());
    let out = uc
        .write(
            request(
                "Projects/uwuwu/Guide",
                "# новое\n",
                ExpectedSha::FromSnapshot,
            ),
            "N",
        )
        .await
        .expect("write ok");
    assert_eq!(out.verdict, fm_guard::FmGuard::Carried);
    let written = wiki.content("Projects/uwuwu/Guide").expect("doc");
    assert!(
        written.contains("custom: keep") && written.contains("lastmod: N"),
        "{written}"
    );
    let writes = wiki.writes.lock().expect("writes");
    assert_eq!(writes[0].2.as_deref(), Some("sha-1"));
}
#[tokio::test]
async fn client_sha_mismatch_conflicts_before_write() {
    let wiki = Arc::new(MemoryWiki::seeded());
    let uc = DocsWriteUseCase::new(wiki.clone());
    let err = uc
        .write(
            request(
                "Projects/uwuwu/Guide",
                "# новое\n",
                ExpectedSha::Sha("stale".into()),
            ),
            "N",
        )
        .await
        .expect_err("conflict");
    assert!(matches!(err, DocsWriteError::Conflict { .. }), "{err:?}");
    assert!(wiki.writes.lock().expect("writes").is_empty());
}
#[tokio::test]
async fn absent_expected_conflicts_when_doc_appeared() {
    let wiki = Arc::new(MemoryWiki::seeded());
    let uc = DocsWriteUseCase::new(wiki.clone());
    let err = uc
        .write(
            request("Projects/uwuwu/Guide", "x\n", ExpectedSha::Absent),
            "N",
        )
        .await
        .expect_err("conflict");
    assert!(matches!(err, DocsWriteError::Conflict { .. }), "{err:?}");
}
#[tokio::test]
async fn create_new_doc_gets_canonical_header() {
    let wiki = Arc::new(MemoryWiki::seeded());
    let uc = DocsWriteUseCase::new(wiki.clone());
    let out = uc
        .write(
            request("Projects/uwuwu/New", "# тело\n", ExpectedSha::Absent),
            "N",
        )
        .await
        .expect("write ok");
    assert_eq!(out.verdict, fm_guard::FmGuard::Created);
    let written = wiki.content("Projects/uwuwu/New").expect("doc");
    assert!(
        written.starts_with("---\ntitle: New\ndate: N\nlastmod: N\n---\n"),
        "{written}"
    );
}
#[tokio::test]
async fn empty_slug_and_root_prefix_refused() {
    let wiki = Arc::new(MemoryWiki::seeded());
    let uc = DocsWriteUseCase::new(wiki.clone());
    let err = uc
        .write(request("  ", "x", ExpectedSha::Absent), "N")
        .await
        .expect_err("empty");
    assert!(matches!(err, DocsWriteError::EmptySlug), "{err:?}");
    let err = uc
        .write(request("Guide", "x\n", ExpectedSha::Absent), "N")
        .await
        .expect_err("root");
    assert!(matches!(err, DocsWriteError::RootPrefix { .. }), "{err:?}");
}
#[tokio::test]
async fn duplicate_id_worsening_refused_before_write() {
    let wiki = Arc::new(MemoryWiki::seeded());
    let uc = DocsWriteUseCase::new(wiki.clone());
    let err = uc
        .write(
            request(
                "Projects/uwuwu/Guide",
                "# тело\n\n| UC-1 | а |\n| UC-1 | дубль |\n",
                ExpectedSha::FromSnapshot,
            ),
            "N",
        )
        .await
        .expect_err("дубль — отказ");
    assert!(
        matches!(
            err,
            DocsWriteError::DuplicateId { ref id, before: 0, after: 2, .. } if id == "UC-1"
        ),
        "{err:?}"
    );
    assert!(
        wiki.writes.lock().expect("writes").is_empty(),
        "записи не было"
    );
}
#[tokio::test]
async fn tree_unavailable_new_doc_duplicate_still_refused() {
    // Ревью-раунд 1 (Common): деградация slug-дерева — не сбой чтения
    // снимка; before нового дока достоверно пуст, гард обязан сработать.
    let wiki = Arc::new(MemoryWiki::seeded());
    wiki.fail_list
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let uc = DocsWriteUseCase::new(wiki.clone());
    let err = uc
        .write(
            request(
                "Projects/uwuwu/NewDup",
                "# тело\n\n| UC-1 | а |\n| UC-1 | дубль |\n",
                ExpectedSha::Absent,
            ),
            "N",
        )
        .await
        .expect_err("дубль нового дока при недоступном дереве — отказ");
    assert!(matches!(err, DocsWriteError::DuplicateId { .. }), "{err:?}");
    assert!(
        wiki.writes.lock().expect("writes").is_empty(),
        "записи не было"
    );
}
#[tokio::test]
async fn snapshot_read_failed_skips_duplicate_guard() {
    // Раскрытый пропуск гарда: чтение снимка упало — before неизвестен,
    // запись идёт прежней деградированной веткой (квитанция называет это).
    let wiki = Arc::new(MemoryWiki::seeded());
    wiki.fail_read
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let uc = DocsWriteUseCase::new(wiki.clone());
    let out = uc
        .write(
            request(
                "Projects/uwuwu/Guide",
                "---\ntitle: X\n---\n\n| UC-1 | а |\n| UC-1 | дубль |\n",
                ExpectedSha::FromSnapshot,
            ),
            "N",
        )
        .await
        .expect("деградированная ветка пишет как прежде");
    assert_eq!(out.degraded, Some("doc read failed"));
    assert_eq!(wiki.writes.lock().expect("writes").len(), 1);
}
