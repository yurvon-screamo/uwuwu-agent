//! Пины записи PG-индекса поиска (uwuwu#3297): батч-переписывание чанков
//! документа и кэш дайджестов задач. Крейт бинарный, lib-таргета нет:
//! модули search и db зеркалятся по #[path] (паттерн semantic_contract).

#![allow(dead_code)]

mod search;

#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;

use search::pg_backend::PgSemanticBackend;
use search::support::{pg_test, FakeWiki, FixedEmbedder, PgTest};
use search::wiki_mirror::mirror_wiki;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use uwuwu_usecase::{
    IssueDigest, IssueIndexSource, IssueStamp, SemanticBackend, UsecaseResult, WikiRepo,
};

pub struct CountingIssues {
    pub stamps: Mutex<Vec<IssueStamp>>,
    pub bodies: Mutex<HashMap<u64, IssueDigest>>,
    pub body_calls: Mutex<Vec<Vec<u64>>>,
}

#[async_trait::async_trait]
impl IssueIndexSource for CountingIssues {
    async fn recent_issue_stamps(&self, _limit: usize) -> UsecaseResult<Vec<IssueStamp>> {
        Ok(self.stamps.lock().expect("stamps").clone())
    }

    async fn recent_issues(
        &self,
        _limit: usize,
        numbers: &[u64],
    ) -> UsecaseResult<Vec<IssueDigest>> {
        self.body_calls
            .lock()
            .expect("calls")
            .push(numbers.to_vec());
        let bodies = self.bodies.lock().expect("bodies");
        Ok(numbers
            .iter()
            .filter_map(|n| bodies.get(n).cloned())
            .collect())
    }
}

impl CountingIssues {
    pub fn set_stamp(&self, number: u64, updated_at_ms: i64) {
        let mut stamps = self.stamps.lock().expect("stamps");
        let entry = IssueStamp {
            number,
            updated_at_ms,
        };
        match stamps.iter_mut().find(|s| s.number == number) {
            Some(s) => *s = entry,
            None => stamps.push(entry),
        }
    }

    pub fn set_body(&self, digest: IssueDigest) {
        self.bodies
            .lock()
            .expect("bodies")
            .insert(digest.number, digest);
    }

    pub fn calls(&self) -> Vec<Vec<u64>> {
        self.body_calls.lock().expect("calls").clone()
    }
}
pub fn task(number: u64, body: &str) -> IssueDigest {
    IssueDigest {
        number,
        title: format!("Задача {number}"),
        body: body.to_string(),
    }
}

fn docs_of(items: &[(&str, &str)]) -> HashMap<String, (String, String)> {
    items
        .iter()
        .map(|(slug, md)| (slug.to_string(), (md.to_string(), format!("sha-{slug}"))))
        .collect()
}

/// Бэкенд над фейком вики; состав вики зеркалится в wiki_docs (гейт
/// прогрева считает покрытие SQL anti-join, uwuwu#3297).
async fn open(
    pg: &PgTest,
    docs: HashMap<String, (String, String)>,
    issues: Option<Arc<dyn IssueIndexSource>>,
) -> PgSemanticBackend {
    mirror_wiki(&pg.pool, &docs).await;
    let wiki: Arc<dyn WikiRepo> = Arc::new(FakeWiki { docs });
    PgSemanticBackend::open(pg.pool.clone(), wiki, issues, Arc::new(FixedEmbedder))
        .await
        .expect("open")
}

/// Кэш дайджестов задач (uwuwu#3297): после переиндексации тик без изменений
/// не запрашивает тела; правка тела со сменой updated_at читает ровно эту
/// задачу; неудача не запоминается и повторяется следующим тиком.
#[tokio::test]
async fn issue_digest_cache_reads_only_changed_bodies() {
    let Some(pg) = pg_test("issue-cache").await else {
        return;
    };
    let issues = Arc::new(CountingIssues {
        stamps: Mutex::new(Vec::new()),
        bodies: Mutex::new(HashMap::new()),
        body_calls: Mutex::new(Vec::new()),
    });
    issues.set_body(task(501, "текст первой задачи про зефиркрипт"));
    issues.set_body(task(502, "текст второй задачи про абрикосовыймаркер"));
    issues.set_stamp(501, 1_000);
    issues.set_stamp(502, 1_000);
    let backend = open(&pg, HashMap::new(), Some(issues.clone())).await;

    assert_eq!(
        backend.sync_index(10).await.expect("тик 1"),
        2,
        "оба дайджеста"
    );
    assert_eq!(
        issues.calls(),
        vec![vec![501, 502]],
        "первый тик читает оба тела"
    );

    issues.body_calls.lock().expect("calls").clear();
    assert_eq!(
        backend.sync_index(10).await.expect("тик 2"),
        0,
        "без изменений"
    );
    assert!(
        issues.calls().iter().all(|numbers| numbers.is_empty()),
        "тик без изменений не запрашивает тела: {:?}",
        issues.calls()
    );

    issues.set_body(task(501, "текст первой задачи после правки"));
    issues.set_stamp(501, 2_000);
    issues.body_calls.lock().expect("calls").clear();
    assert_eq!(
        backend.sync_index(10).await.expect("тик 3"),
        1,
        "правка одной задачи"
    );
    assert_eq!(
        issues.calls(),
        vec![vec![501]],
        "читает ровно изменившуюся задачу"
    );
    let hits = backend
        .fulltext(&["правки".to_string()], 5)
        .await
        .expect("fulltext");
    assert_eq!(
        hits,
        vec!["task-501".to_string()],
        "новый текст в индексе: {hits:?}"
    );

    // Задача выпала из окна recent_issue_stamps: её запись уходит из кэша.
    issues.set_body(task(502, "текст второй задачи после возврата"));
    issues.set_stamp(502, 3_000);
    issues.body_calls.lock().expect("calls").clear();
    assert_eq!(backend.sync_index(10).await.expect("тик 4"), 1);
    assert_eq!(issues.calls(), vec![vec![502]]);
    pg.cleanup().await;
}
