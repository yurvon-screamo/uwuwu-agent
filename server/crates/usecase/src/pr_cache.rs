//! Кэш проб PR (#2439): generic-обёртка над `Arc<dyn PrGateway>` —
//! одна проба на TTL-окно вместо поллинга каждой сессией своим
//! `gh`-вотчером. Кэшируется только `Ok`-проба, кроме `Deferred`
//! (гейт сам есть состояние; кэш не должен маскировать его
//! истечение); `Err` не кэшируется. Одиночный полёт — один глобальный
//! мьютекс проб: параллельные вызовы одной пробы сливаются в один
//! вызов внутреннего гейта (выбор в пользу простоты, #2439).
//! `merge()` ДО делегирования инвалидирует записи, где ключ-PR
//! совпадает с merge-URL или сохранённый `probe.url` равен ему, —
//! перепроба гонки мержа (#2440) после отказа мержа гарантированно
//! идёт в сеть и не получает до-мержевый кэш.

use crate::error::UsecaseResult;
use crate::ports::{PrGateway, PrProbe, PrState};
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

/// TTL кэша пробы PR: окно, в котором повторные вопросы сессий и
/// тиков автомержа платят одну пробу, а не квоту на каждый вызов.
pub const PR_CACHE_TTL: Duration = Duration::from_secs(60);

#[derive(Clone, PartialEq, Eq, Hash)]
struct ProbeKey {
    repo: String,
    url: Option<String>,
    branch: Option<String>,
}

struct CacheEntry {
    probed_at: Instant,
    epoch_secs: i64,
    probe: PrProbe,
}

pub struct CachedPrGateway {
    inner: Arc<dyn PrGateway>,
    ttl: Duration,
    cells: std::sync::Mutex<HashMap<ProbeKey, CacheEntry>>,
    flight: Mutex<()>,
}

impl CachedPrGateway {
    pub fn new(inner: Arc<dyn PrGateway>) -> Self {
        Self::with_ttl(inner, PR_CACHE_TTL)
    }

    /// Тест-шов TTL (прецедент `CachedQuotaProbe::with_ttl`).
    pub(crate) fn with_ttl(inner: Arc<dyn PrGateway>, ttl: Duration) -> Self {
        Self {
            inner,
            ttl,
            cells: std::sync::Mutex::new(HashMap::new()),
            flight: Mutex::new(()),
        }
    }

    pub fn ttl(&self) -> Duration {
        self.ttl
    }

    fn fresh(&self, key: &ProbeKey) -> Option<(PrProbe, i64)> {
        let cells = self.cells.lock().expect("pr cache lock");
        let entry = cells.get(key)?;
        (entry.probed_at.elapsed() < self.ttl).then(|| (entry.probe.clone(), entry.epoch_secs))
    }

    /// Проба с метаданными для рендера тула: (результат, из_кэша,
    /// epoch-секунды пробы). Попадание в кэш во время взведённого
    /// гейта отдаёт запись не старше TTL с маркировкой `cached` —
    /// честная устарелость, не маскировка.
    pub async fn probe_meta(
        &self,
        project_repo: &str,
        pr_url: Option<&str>,
        branch: Option<&str>,
    ) -> (UsecaseResult<PrProbe>, bool, i64) {
        let key = ProbeKey {
            repo: project_repo.to_string(),
            url: pr_url.filter(|u| !u.is_empty()).map(str::to_string),
            branch: branch.filter(|b| !b.is_empty()).map(str::to_string),
        };
        if let Some((probe, epoch)) = self.fresh(&key) {
            return (Ok(probe), true, epoch);
        }
        let _guard = self.flight.lock().await;
        if let Some((probe, epoch)) = self.fresh(&key) {
            return (Ok(probe), true, epoch);
        }
        let result = self.inner.probe(project_repo, pr_url, branch).await;
        let epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        if let Ok(probe) = &result {
            if !matches!(probe.state, PrState::Deferred { .. }) {
                self.cells.lock().expect("pr cache lock").insert(
                    key,
                    CacheEntry {
                        probed_at: Instant::now(),
                        epoch_secs: epoch,
                        probe: probe.clone(),
                    },
                );
            }
        }
        (result, false, epoch)
    }
}

#[async_trait]
impl PrGateway for CachedPrGateway {
    async fn probe(
        &self,
        project_repo: &str,
        pr_url: Option<&str>,
        branch: Option<&str>,
    ) -> UsecaseResult<PrProbe> {
        let (result, _, _) = self.probe_meta(project_repo, pr_url, branch).await;
        result
    }

    async fn merge(&self, project_repo: &str, pr_url: &str) -> UsecaseResult<()> {
        // Инвалидация ДО делегирования, при любом исходе мержа (#2439):
        // веточная запись того же PR (ключ без URL, probe.url —
        // канонический) сбрасывается вторым условием.
        self.cells
            .lock()
            .expect("pr cache lock")
            .retain(|key, entry| {
                key.url.as_deref() != Some(pr_url) && entry.probe.url.as_deref() != Some(pr_url)
            });
        self.inner.merge(project_repo, pr_url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::UsecaseError;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Фейк со счётчиком вызовов и очередью исходов; `delay` держит
    /// пробу в полёте для пина одиночного полёта.
    struct FakePr {
        calls: AtomicUsize,
        outcomes: std::sync::Mutex<Vec<UsecaseResult<PrProbe>>>,
        delay: Duration,
        url: Option<String>,
    }

    impl FakePr {
        fn new(outcomes: Vec<UsecaseResult<PrProbe>>) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                outcomes: std::sync::Mutex::new(outcomes),
                delay: Duration::ZERO,
                url: None,
            }
        }
        fn calls(&self) -> usize {
            self.calls.load(Ordering::Relaxed)
        }
    }

    fn open() -> PrState {
        PrState::Open {
            mergeable: true,
            ci_green: true,
            base_fresh: true,
        }
    }

    #[async_trait]
    impl PrGateway for FakePr {
        async fn probe(
            &self,
            _repo: &str,
            _pr: Option<&str>,
            _branch: Option<&str>,
        ) -> UsecaseResult<PrProbe> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            if !self.delay.is_zero() {
                tokio::time::sleep(self.delay).await;
            }
            let mut outcomes = self.outcomes.lock().unwrap();
            let next = if outcomes.len() > 1 {
                outcomes.remove(0)
            } else {
                outcomes.first().cloned().unwrap_or_else(|| {
                    Ok(PrProbe {
                        state: open(),
                        url: self.url.clone(),
                    })
                })
            };
            next
        }

        async fn merge(&self, _repo: &str, _pr: &str) -> UsecaseResult<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn ttl_hit_then_expiry_reprobes() {
        let fake = Arc::new(FakePr::new(vec![]));
        let cache = CachedPrGateway::with_ttl(fake.clone(), Duration::from_millis(50));
        let (_, hit1, _) = cache.probe_meta("o/r", None, Some("b")).await;
        let (_, hit2, _) = cache.probe_meta("o/r", None, Some("b")).await;
        assert!(!hit1 && hit2, "вторая проба — из кэша");
        assert_eq!(fake.calls(), 1);
        tokio::time::sleep(Duration::from_millis(70)).await;
        let (_, hit3, _) = cache.probe_meta("o/r", None, Some("b")).await;
        assert!(!hit3, "после TTL — свежая проба");
        assert_eq!(fake.calls(), 2);
    }

    #[tokio::test]
    async fn deferred_and_err_are_not_cached() {
        let deferred = PrProbe {
            state: PrState::Deferred {
                reset_epoch: Some(9_999_999_999),
                retry_after_secs: None,
            },
            url: None,
        };
        let fake = Arc::new(FakePr::new(vec![Ok(deferred)]));
        let cache = CachedPrGateway::new(fake.clone());
        cache.probe("o/r", None, Some("b")).await.unwrap();
        cache.probe("o/r", None, Some("b")).await.unwrap();
        assert_eq!(
            fake.calls(),
            2,
            "Deferred не кэшируется: гейт сам — состояние"
        );

        let fake = Arc::new(FakePr::new(vec![Err(UsecaseError::Pr("boom".into()))]));
        let cache = CachedPrGateway::new(fake.clone());
        assert!(cache.probe("o/r", None, Some("b")).await.is_err());
        assert!(cache.probe("o/r", None, Some("b")).await.is_err());
        assert_eq!(fake.calls(), 2, "Err не кэшируется");
    }

    #[tokio::test]
    async fn single_flight_merges_parallel_probes() {
        let mut fake = FakePr::new(vec![]);
        fake.delay = Duration::from_millis(60);
        let fake = Arc::new(fake);
        let cache = Arc::new(CachedPrGateway::new(fake.clone()));
        let a = cache.clone();
        let b = cache.clone();
        let (ra, rb) = tokio::join!(
            a.probe_meta("o/r", None, Some("b")),
            b.probe_meta("o/r", None, Some("b")),
        );
        assert!(ra.0.is_ok() && rb.0.is_ok());
        assert_eq!(fake.calls(), 1, "параллельные пробы слились в одну");
    }

    #[tokio::test]
    async fn merge_invalidates_by_probe_url_of_branch_entry() {
        // Ключ веточной пробы URL не несёт; канонический probe.url
        // обязан сбросить запись на merge(url) — свежесть перепробы #2440.
        let canonical = "https://github.com/o/r/pull/7";
        let mut fake = FakePr::new(vec![]);
        fake.url = Some(canonical.into());
        let fake = Arc::new(fake);
        let cache = CachedPrGateway::new(fake.clone());
        cache.probe("o/r", None, Some("work/task-1")).await.unwrap();
        cache.probe("o/r", None, Some("work/task-1")).await.unwrap();
        assert_eq!(fake.calls(), 1, "веточная проба закэширована");
        cache.merge("o/r", canonical).await.unwrap();
        cache
            .probe("o/r", Some(canonical), Some("work/task-1"))
            .await
            .unwrap();
        assert_eq!(fake.calls(), 2, "merge инвалидировал — проба свежая");
    }
}
