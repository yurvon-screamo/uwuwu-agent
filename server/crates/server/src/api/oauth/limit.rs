//! Per-IP лимитер с эвикцией (#1814): окно фиксированное,
//! протухшие окна подметаются на каждой проверке, сверх капа — 429.

use std::collections::HashMap;
use std::sync::Mutex;

/// Кап distinct IP в одном окне: дальше — 429, а не рост без границы.
pub const IP_CAP: usize = 100_000;

pub struct IpLimiter {
    hits: Mutex<HashMap<String, (u64, u32)>>,
    limit: u32,
    window_ms: u64,
    clock: std::sync::Arc<dyn uwuwu_usecase::Clock>,
}

impl IpLimiter {
    pub fn new(
        limit: u32,
        window_ms: u64,
        clock: std::sync::Arc<dyn uwuwu_usecase::Clock>,
    ) -> Self {
        Self {
            hits: Mutex::new(HashMap::new()),
            limit,
            window_ms,
            clock,
        }
    }

    /// Ok — проходить; Err(секунды) — 429 + Retry-After.
    pub fn check(&self, ip: &str) -> Result<(), u64> {
        let now = self.clock.now_ms();
        let mut hits = self.hits.lock().expect("oauth limiter lock");
        hits.retain(|_, (start, _)| now.saturating_sub(*start) <= self.window_ms);
        if hits.len() >= IP_CAP && !hits.contains_key(ip) {
            return Err(self.window_ms.div_ceil(1000).max(1));
        }
        let entry = hits.entry(ip.to_string()).or_insert((now, 0));
        if now.saturating_sub(entry.0) > self.window_ms {
            *entry = (now, 0);
        }
        entry.1 += 1;
        if entry.1 > self.limit {
            let left_ms = self.window_ms.saturating_sub(now.saturating_sub(entry.0));
            Err(left_ms.div_ceil(1000).max(1))
        } else {
            Ok(())
        }
    }

    /// Остаток попыток в текущем окне IP (#2531, контракт S5):
    /// лимит минус использовано; окна нет или оно протухло — полный
    /// лимит. Чтение без инкремента: вызов остаток не расходует.
    pub fn remaining(&self, ip: &str) -> u32 {
        let now = self.clock.now_ms();
        let hits = self.hits.lock().expect("oauth limiter lock");
        match hits.get(ip) {
            Some((start, used)) if now.saturating_sub(*start) <= self.window_ms => {
                self.limit.saturating_sub(*used)
            }
            _ => self.limit,
        }
    }

    /// Сброс окна одного IP (успешный вход веб-UI, #2383): счётчик
    /// снят, следующее окно начнётся с ближайшей попытки.
    pub fn reset(&self, ip: &str) {
        let mut hits = self.hits.lock().expect("ip limiter lock");
        hits.remove(ip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::oauth::support::FakeClock;

    fn limiter(limit: u32, clock: &std::sync::Arc<FakeClock>) -> IpLimiter {
        IpLimiter::new(
            limit,
            15 * 60_000,
            clock.clone() as std::sync::Arc<dyn uwuwu_usecase::Clock>,
        )
    }

    #[test]
    fn expired_windows_are_evicted() {
        let clock = std::sync::Arc::new(FakeClock::new(0));
        let lim = limiter(1, &clock);
        assert!(lim.check("a").is_ok());
        assert!(lim.check("a").is_err());
        clock.advance_ms(16 * 60_000);
        assert!(lim.check("b").is_ok(), "протухшее окно a подметено");
        assert_eq!(lim.hits.lock().unwrap().len(), 1);
    }

    #[test]
    fn reset_clears_window_for_ip() {
        let clock = std::sync::Arc::new(FakeClock::new(0));
        let lim = limiter(1, &clock);
        assert!(lim.check("a").is_ok());
        assert!(lim.check("a").is_err());
        lim.reset("a");
        assert!(lim.check("a").is_ok(), "сброс открывает новое окно");
        assert!(lim.check("b").is_ok(), "соседний IP reset не трогает");
    }

    #[test]
    fn remaining_counts_down_without_spending() {
        let clock = std::sync::Arc::new(FakeClock::new(0));
        let lim = limiter(3, &clock);
        assert_eq!(lim.remaining("a"), 3, "окна ещё нет — полный лимит");
        assert!(lim.check("a").is_ok());
        assert_eq!(lim.remaining("a"), 2);
        assert_eq!(lim.remaining("a"), 2, "чтение не расходует попытку");
        assert!(lim.check("a").is_ok());
        assert!(lim.check("a").is_ok());
        assert_eq!(lim.remaining("a"), 0, "окно исчерпано");
        assert!(lim.check("a").is_err());
        lim.reset("a");
        assert_eq!(lim.remaining("a"), 3, "reset возвращает полный лимит");
        assert!(lim.check("a").is_ok());
        clock.advance_ms(16 * 60_000);
        assert_eq!(lim.remaining("a"), 3, "протухшее окно — снова лимит");
    }

    #[test]
    fn limit_counts_per_ip() {
        let clock = std::sync::Arc::new(FakeClock::new(0));
        let lim = limiter(2, &clock);
        assert!(lim.check("a").is_ok());
        assert!(lim.check("a").is_ok());
        assert!(lim.check("a").is_err());
        assert!(lim.check("b").is_ok());
    }
}
