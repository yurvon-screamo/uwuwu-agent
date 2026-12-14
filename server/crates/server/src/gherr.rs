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

/// Потолок правдоподобности задержки гейта (#2345, #2439): окно квоты
/// GitHub — до часа, сутки с запасом; абсурдный reset/Retry-After из
/// заголовков за этим порогом не взводит гейт навсегда.
const MAX_PLAUSIBLE_DELAY_SECS: u64 = 86_400;

/// Чем взведён гейт: определяет матрицу полей `PrState::Deferred`
/// (Core с reset — epoch; всё прочее — остаток секунд до дедлайна).
#[derive(Debug, Clone, Copy)]
enum ArmedKind {
    Reset(i64),
    Backoff,
}

/// Общий defer-гейт GitHub-квоты аккаунта (#2345, возвращён #2439):
/// Core- и Secondary-отказ взводит дедлайн; повторный arm дедлайн не
/// укорачивает; Permission гейт не взводит. Один инстанс живёт в
/// `GhPrGateway` — проба автомержа и MCP-тул `pr_status` делят его
/// через один шлюз.
#[derive(Debug, Default)]
pub struct RestDeferGate {
    blocked: std::sync::RwLock<Option<(std::time::Instant, ArmedKind)>>,
}

impl RestDeferGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Дедлайн, если гейт ещё активен в момент `now`.
    pub fn blocked_until(&self, now: std::time::Instant) -> Option<std::time::Instant> {
        self.blocked
            .read()
            .expect("rest defer gate lock")
            .filter(|(until, _)| *until > now)
            .map(|(until, _)| until)
    }

    /// Состояние `Deferred` по живому дедлайну (None — гейт не взведён
    /// или срок вышел). Secondary и Core-без-reset несут эффективные
    /// секунды гейта, не сырое значение заголовка.
    pub fn deferred_state(&self, now: std::time::Instant) -> Option<uwuwu_usecase::PrState> {
        let guard = self.blocked.read().expect("rest defer gate lock");
        let (until, kind) = match *guard {
            Some(entry) if entry.0 > now => entry,
            _ => return None,
        };
        let retry_after_secs = until.duration_since(now).as_secs().max(1);
        Some(match kind {
            ArmedKind::Reset(epoch) => uwuwu_usecase::PrState::Deferred {
                reset_epoch: Some(epoch),
                retry_after_secs: None,
            },
            ArmedKind::Backoff => uwuwu_usecase::PrState::Deferred {
                reset_epoch: None,
                retry_after_secs: Some(retry_after_secs),
            },
        })
    }

    /// Взведение: Core с правдоподобным reset в будущем — дедлайн по
    /// reset; Core без reset/GraphQL — backoff; Secondary — его
    /// Retry-After под тем же суточным капом. `checked_add` против
    /// переполнения `Instant`. True — установлен/продлён.
    pub fn arm(
        &self,
        fail: &GhFail,
        now: std::time::Instant,
        epoch_now: i64,
        backoff: std::time::Duration,
    ) -> bool {
        let fallback = now.checked_add(backoff).unwrap_or(now);
        let (candidate, kind) = match fail {
            GhFail::Core { reset_epoch } => match reset_epoch {
                Some(reset)
                    if *reset > epoch_now
                        && (*reset - epoch_now) as u64 <= MAX_PLAUSIBLE_DELAY_SECS =>
                {
                    let delta = std::time::Duration::from_secs((*reset - epoch_now) as u64);
                    (
                        now.checked_add(delta).unwrap_or(fallback),
                        ArmedKind::Reset(*reset),
                    )
                }
                _ => (fallback, ArmedKind::Backoff),
            },
            GhFail::Secondary { retry_after_secs } => {
                let effective = (*retry_after_secs).min(MAX_PLAUSIBLE_DELAY_SECS);
                (
                    now.checked_add(std::time::Duration::from_secs(effective))
                        .unwrap_or(fallback),
                    ArmedKind::Backoff,
                )
            }
            GhFail::Permission => return false,
        };
        let mut guard = self.blocked.write().expect("rest defer gate lock");
        match *guard {
            Some((until, _)) if until >= candidate => false,
            _ => {
                *guard = Some((candidate, kind));
                true
            }
        }
    }

    /// Взведение по живому отказу: backoff передаёт вызывающий из
    /// runtime; warn только при фактическом взведении/продлении.
    pub fn arm_with_warn(&self, fail: &GhFail, backoff: std::time::Duration) -> bool {
        let now = std::time::Instant::now();
        let epoch_now = chrono::Utc::now().timestamp();
        if self.arm(fail, now, epoch_now, backoff) {
            // Фактический остаток дедлайна, не переданный backoff (#2345).
            let deadline_secs = self
                .blocked_until(now)
                .map_or(0, |until| until.duration_since(now).as_secs());
            tracing::warn!(
                event = "rest.rate_limited",
                fail = %fail,
                deadline_secs,
                "GitHub rate limit: общий defer-гейт взведён (#2439)"
            );
            true
        } else {
            false
        }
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
