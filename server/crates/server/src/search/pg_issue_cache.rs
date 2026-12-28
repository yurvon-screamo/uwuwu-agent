//! Кэш дайджестов задач (uwuwu#3297): тик синка читает `statement`/`result`
//! только задач, у которых сменился `updated_at` (или записи нет в кэше).
//! Прежний путь читал тела последних `recent_issues_cap` задач на каждом
//! тике. Запись старше ISSUE_CACHE_TTL перечитывается — страховка от
//! автора записи тела без смены `updated_at`. Вынесено из pg_backend.rs
//! (лимит размера файла).

use super::pg_backend::{DocSyncOutcome, PgSemanticBackend, SyncGuard};
use super::semantic::chunk_text;
use crate::db;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use uwuwu_usecase::{IssueStamp, UsecaseResult};

pub(super) const ISSUE_CACHE_TTL: Duration = Duration::from_secs(6 * 60 * 60);

/// номер задачи → (когда прочитали, `updated_at` прочитанной версии в ms).
pub(super) struct IssueCache {
    seen: Mutex<HashMap<u64, (Instant, i64)>>,
    ttl: Duration,
}

impl Default for IssueCache {
    fn default() -> Self {
        Self {
            seen: Mutex::default(),
            ttl: ISSUE_CACHE_TTL,
        }
    }
}

impl IssueCache {
    /// Номера задач, чьи тела нужно прочитать в этом тике; записи вне
    /// окна `recent_issue_stamps` уходят из кэша.
    fn stale(&self, stamps: &[IssueStamp]) -> Vec<u64> {
        let mut seen = self.seen.lock().expect("issue cache lock");
        let numbers: std::collections::HashSet<u64> =
            stamps.iter().map(|stamp| stamp.number).collect();
        seen.retain(|number, _| numbers.contains(number));
        stamps
            .iter()
            .filter(|stamp| {
                seen.get(&stamp.number).is_none_or(|(at, known)| {
                    *known < stamp.updated_at_ms || at.elapsed() >= self.ttl
                })
            })
            .map(|stamp| stamp.number)
            .collect()
    }

    fn remember(&self, number: u64, updated_at: i64) {
        self.seen
            .lock()
            .expect("issue cache lock")
            .insert(number, (Instant::now(), updated_at));
    }
}

impl PgSemanticBackend {
    pub(super) async fn sync_issues(
        &self,
        budget: usize,
        changed: usize,
        known: &HashMap<String, String>,
        guard: &mut SyncGuard,
    ) -> UsecaseResult<usize> {
        let Some(issues) = &self.issues else {
            return Ok(changed);
        };
        let cap = uwuwu_usecase::runtime_values::recent_issues_cap();
        let stamps = issues.recent_issue_stamps(cap).await?;
        let numbers = self.issue_cache.stale(&stamps);
        if numbers.is_empty() {
            return Ok(changed);
        }
        let mut changed = changed;
        let updated_at_of = |number: u64| {
            stamps
                .iter()
                .find(|stamp| stamp.number == number)
                .map(|stamp| stamp.updated_at_ms)
                .unwrap_or_default()
        };
        for digest in issues.recent_issues(cap, &numbers).await? {
            if guard.spent(changed) >= budget {
                break;
            }
            let slug = format!("task-{}", digest.number);
            let stamp = updated_at_of(digest.number);
            match self.sync_issue_digest(&digest, known).await {
                Ok(outcome) => {
                    // Тело прочитано: до смены updated_at (или TTL) не перечитываем.
                    self.issue_cache.remember(digest.number, stamp);
                    if let DocSyncOutcome::Reindexed = outcome {
                        changed += 1;
                        guard.on_reindexed();
                    }
                }
                // Неудача не запоминается: следующий тик пробует снова (#2773).
                Err(e) => guard.on_failed(&slug, &e)?,
            }
        }
        Ok(changed)
    }

    /// Дайджест задачи: заголовок плюс тело, обрезанное до digest_chars.
    pub(super) async fn sync_issue_digest(
        &self,
        digest: &uwuwu_usecase::IssueDigest,
        known: &HashMap<String, String>,
    ) -> UsecaseResult<DocSyncOutcome> {
        let slug = format!("task-{}", digest.number);
        let text = format!(
            "#{} {}\n\n{}",
            digest.number,
            digest.title,
            digest
                .body
                .chars()
                .take(uwuwu_usecase::runtime_values::digest_chars())
                .collect::<String>()
        );
        let hash = db::doc_hash(&text);
        if known.get(&slug).map(String::as_str) == Some(hash.as_str()) {
            return Ok(DocSyncOutcome::Unchanged);
        }
        let texts = chunk_text(&text);
        self.reindex(&slug, texts, &hash).await?;
        Ok(DocSyncOutcome::Reindexed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uwuwu_usecase::IssueStamp;

    fn stamp(number: u64, updated_at_ms: i64) -> IssueStamp {
        IssueStamp {
            number,
            updated_at_ms,
        }
    }

    fn stale(cache: &IssueCache, stamps: &[IssueStamp]) -> Vec<u64> {
        cache.stale(stamps)
    }

    /// Правила кэша (uwuwu#3297): новая запись и сдвиг updated_at читаются,
    /// та же метка — нет; запись вне окна уходит из кэша.
    #[test]
    fn same_stamp_is_skipped_and_changed_stamp_is_reread() {
        let cache = IssueCache::default();
        assert_eq!(stale(&cache, &[stamp(7, 100), stamp(8, 100)]), vec![7, 8]);
        cache.remember(7, 100);
        cache.remember(8, 100);
        assert_eq!(stale(&cache, &[stamp(7, 100), stamp(8, 101)]), vec![8]);
        assert_eq!(
            stale(&cache, &[stamp(7, 100)]),
            Vec::<u64>::new(),
            "8 выпала из окна"
        );
        cache.remember(7, 100);
        assert_eq!(stale(&cache, &[stamp(7, 101), stamp(9, 100)]), vec![7, 9]);
    }

    /// Запись старше TTL перечитывается даже при той же метке.
    #[test]
    fn expired_entry_is_reread() {
        let cache = IssueCache {
            seen: Mutex::default(),
            ttl: Duration::ZERO,
        };
        cache.remember(7, 100);
        assert_eq!(stale(&cache, &[stamp(7, 100)]), vec![7]);
    }
}
