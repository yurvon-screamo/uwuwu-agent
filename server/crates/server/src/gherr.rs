//! Классификация GitHub HTTP-отказов: rate limit vs permission —
//! громкий текст с reset-временем вместо голого «HTTP 403» (#1156).
//! Врезается в транспорты github/ и wiki/ до их сырых сообщений:
//! классифицированный 403/429 → Err, остальные статусы — None
//! (404/422-толерантные ветки коллбэков не затронуты).

use reqwest::header::HeaderMap;
use reqwest::StatusCode;
use std::fmt;

/// Класс отказа GitHub API (по заголовкам квоты/ретрая).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GhFail {
    /// Core-квота исчерпана (`X-RateLimit-Remaining: 0`).
    Core {
        /// Epoch-секунды сброса окна (`X-RateLimit-Reset`), если отдал.
        reset_epoch: Option<i64>,
    },
    /// Secondary rate limit — abuse-детект (`Retry-After`).
    Secondary {
        /// Секунды до повтора (`Retry-After`).
        retry_after_secs: u64,
    },
    /// Настоящий отказ доступа: 403 без rate-limit признаков.
    Permission,
}

impl fmt::Display for GhFail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Core { reset_epoch } => {
                write!(f, "GitHub rate limit (core): the quota is exhausted")?;
                if let Some(epoch) = reset_epoch {
                    let now = chrono::Utc::now();
                    write!(f, ", reset {}", format_reset(*epoch, now))?;
                }
                write!(f, " — wait or defer the turn")
            }
            Self::Secondary { retry_after_secs } => write!(
                f,
                "GitHub rate limit (secondary): Retry-After {retry_after_secs}s — back off, do not hammer retries"
            ),
            Self::Permission => write!(
                f,
                "HTTP 403 (not rate limit): check GH_TOKEN / the token's permissions"
            ),
        }
    }
}

/// Классификация REST-отказа по статусу и заголовкам ответа.
/// Порядок веток — спецификация приоритета: сначала core
/// (`remaining: 0` — независимо от наличия `Retry-After`), затем
/// secondary, затем permission. Прочие статусы → None.
pub fn classify(status: StatusCode, headers: &HeaderMap) -> Option<GhFail> {
    let code = status.as_u16();
    if code != 403 && code != 429 {
        return None;
    }
    let header_num = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
    };
    if header_num("x-ratelimit-remaining").and_then(|v| v.parse::<u64>().ok()) == Some(0) {
        let reset_epoch = header_num("x-ratelimit-reset").and_then(|v| v.parse::<i64>().ok());
        return Some(GhFail::Core { reset_epoch });
    }
    if let Some(retry_after_secs) = header_num("retry-after").and_then(|v| v.parse::<u64>().ok()) {
        return Some(GhFail::Secondary { retry_after_secs });
    }
    if code == 403 {
        return Some(GhFail::Permission);
    }
    None
}

/// Классификация GraphQL-лимита внутри 200-ответа. Два живых формата
/// GitHub (#1243): легаси `type:"RATE_LIMITED"` и новый `type:"RATE_LIMIT",
/// code:"graphql_rate_limit"` — общий знаменатель type-подстроки
/// «RATE_LIMIT» покрывает оба; fallback — message про rate limit.
/// Заголовков квоты в теле нет — reset неизвестен.
pub fn classify_gql_errors(body: &serde_json::Value) -> Option<GhFail> {
    let errors = body.get("errors")?.as_array()?;
    let limited = errors.iter().any(|error| {
        let is_limited_type = error
            .get("type")
            .and_then(|t| t.as_str())
            .is_some_and(|t| t.to_uppercase().contains("RATE_LIMIT"));
        let is_limited_message = error
            .get("message")
            .and_then(|m| m.as_str())
            .is_some_and(|m| m.to_ascii_lowercase().contains("rate limit"));
        is_limited_type || is_limited_message
    });
    limited.then_some(GhFail::Core { reset_epoch: None })
}

/// Общий defer-гейт hub-owned REST (#2345): Core-отказ взводит дедлайн до reset.
#[derive(Debug, Default)]
pub struct RestDeferGate {
    blocked_until: std::sync::RwLock<Option<std::time::Instant>>,
}

impl RestDeferGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Дедлайн, если гейт ещё активен в момент `now`.
    pub fn blocked_until(&self, now: std::time::Instant) -> Option<std::time::Instant> {
        self.blocked_until
            .read()
            .expect("rest defer gate lock")
            .filter(|until| *until > now)
    }

    /// Взведение: только Core; дедлайн — reset в будущем иначе backoff;
    /// повторный arm не укорачивает; true — установлен/продлён.
    pub fn arm(
        &self,
        fail: &GhFail,
        now: std::time::Instant,
        epoch_now: i64,
        backoff: std::time::Duration,
    ) -> bool {
        let GhFail::Core { reset_epoch } = fail else {
            return false;
        };
        // reset — произвольный i64 из заголовка: абсурдно далёкий срок
        // не переполняет Instant и не взводит гейт навсегда (потолок —
        // сутки при окне GitHub до часа); сомнительный reset → backoff.
        const MAX_PLAUSIBLE_RESET_SECS: u64 = 86_400;
        let fallback = now.checked_add(backoff).unwrap_or(now);
        let candidate = match reset_epoch {
            Some(reset)
                if *reset > epoch_now
                    && (*reset - epoch_now) as u64 <= MAX_PLAUSIBLE_RESET_SECS =>
            {
                let delta = std::time::Duration::from_secs((*reset - epoch_now) as u64);
                now.checked_add(delta).unwrap_or(fallback)
            }
            _ => fallback,
        };
        let mut guard = self.blocked_until.write().expect("rest defer gate lock");
        match *guard {
            Some(until) if until >= candidate => false,
            _ => {
                *guard = Some(candidate);
                true
            }
        }
    }

    /// Взведение по живому отказу: warn только при фактическом
    /// взведении/продлении; бэкофф передаёт вызывающий из runtime.
    pub fn arm_with_warn(&self, fail: &GhFail, backoff: std::time::Duration) -> bool {
        let now = std::time::Instant::now();
        let epoch_now = chrono::Utc::now().timestamp();
        if self.arm(fail, now, epoch_now, backoff) {
            // Фактический остаток дедлайна, не переданный backoff (ревью #2345 Low).
            let deadline_secs = self
                .blocked_until(now)
                .map_or(0, |until| until.duration_since(now).as_secs());
            tracing::warn!(
                event = "rest.rate_limited",
                fail = %fail,
                deadline_secs,
                "REST core rate limit: общий defer-гейт хаба взведён (#2345)"
            );
            true
        } else {
            false
        }
    }

    /// Локальный отказ гейта: тег `is_rate_limited`, путь, остаток.
    pub fn blocked_refusal(&self, path: &str, now: std::time::Instant) -> Option<String> {
        self.blocked_until(now).map(|until| {
            format!(
                "gh rest [RATE_LIMITED]: {path}: core quota exhausted, backoff for another {:?}",
                until.duration_since(now)
            )
        })
    }
}

/// Reset-время для текста ошибки: абсолют UTC + относительное «через ~N мин».
pub fn format_reset(reset_epoch: i64, now: chrono::DateTime<chrono::Utc>) -> String {
    let reset = chrono::DateTime::from_timestamp(reset_epoch, 0);
    let Some(reset) = reset else {
        return format!("epoch {reset_epoch}");
    };
    let wait_min = (reset - now).num_minutes().max(0);
    format!(
        "{} UTC (in ~{wait_min} min)",
        reset.format("%Y-%m-%d %H:%M")
    )
}
