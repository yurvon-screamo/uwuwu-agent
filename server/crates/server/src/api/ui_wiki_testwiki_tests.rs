//! In-memory WikiRepo для проб вики-UI (#2414): слаги с sha,
//! проверяемая запись, удаление с коммитом.

use std::collections::HashMap;
use std::sync::Mutex;
use uwuwu_usecase::{fm_guard, AppendOutcome, DocSnapshot, UsecaseResult, WikiRepo};

pub(crate) struct MemoryWiki {
    docs: Mutex<HashMap<String, (String, String)>>,
    seq: Mutex<u64>,
}

impl MemoryWiki {
    pub(crate) fn seeded() -> Self {
        let mut docs = HashMap::new();
        docs.insert(
            "Projects/uwuwu/Guide".into(),
            (
                "---\ntitle: Старое\ncustom: keep\nlastmod: L\n---\n\n# Тело\n".into(),
                "sha-1".into(),
            ),
        );
        docs.insert(
            "Experience/Note".into(),
            (
                "---\ntitle: Заметка\nlastmod: L2\n---\n\nтекст\n".into(),
                "sha-9".into(),
            ),
        );
        Self {
            docs: Mutex::new(docs),
            seq: Mutex::new(1),
        }
    }
    pub(crate) fn get(&self, slug: &str) -> Option<(String, String)> {
        self.docs.lock().expect("docs").get(slug).cloned()
    }
}

#[async_trait::async_trait]
impl WikiRepo for MemoryWiki {
    async fn read_doc(&self, slug: &str) -> UsecaseResult<Option<String>> {
        Ok(self.get(slug).map(|d| d.0))
    }
    async fn read_doc_snapshot(&self, slug: &str) -> UsecaseResult<Option<DocSnapshot>> {
        Ok(self
            .get(slug)
            .map(|(content, blob_sha)| DocSnapshot { content, blob_sha }))
    }
    async fn read_doc_with_sha(&self, slug: &str) -> UsecaseResult<Option<DocSnapshot>> {
        self.read_doc_snapshot(slug).await
    }
    async fn list_docs(&self, prefix: &str) -> UsecaseResult<Vec<String>> {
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
            .map(|(s, d)| (s.clone(), d.1.clone()))
            .collect())
    }
    async fn write_doc_checked(
        &self,
        slug: &str,
        content: &str,
        _m: &str,
        expected: Option<&str>,
    ) -> UsecaseResult<()> {
        let mut seq = self.seq.lock().expect("seq");
        *seq += 1;
        let sha = format!("sha-{seq}");
        let _ = expected;
        self.docs
            .lock()
            .expect("docs")
            .insert(slug.into(), (content.into(), sha));
        Ok(())
    }
    async fn write_doc(&self, slug: &str, content: &str, m: &str) -> UsecaseResult<()> {
        self.write_doc_checked(slug, content, m, None).await
    }
    async fn append_doc(
        &self,
        _s: &str,
        _l: &str,
        _m: &str,
        _n: &str,
    ) -> UsecaseResult<AppendOutcome> {
        Ok(AppendOutcome {
            lines: 0,
            fm: fm_guard::AppendFm::NoHeader,
        })
    }
    async fn delete_doc(
        &self,
        slug: &str,
        _sha: &str,
        _m: &str,
    ) -> UsecaseResult<uwuwu_usecase::DocDeleteCommit> {
        self.docs.lock().expect("docs").remove(slug);
        Ok(uwuwu_usecase::DocDeleteCommit {
            commit_sha: "c1".into(),
            post_check: uwuwu_usecase::PostCheck::ConfirmedAbsent,
        })
    }
}
