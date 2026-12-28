//! Нативные ошибки юзкейс-слоя: типизированные контексты отказов
//! портов/оркестрации. Никаких багов-сумок (anyhow) — конкретный вид
//! отказа виден в типе; динамическая деталь живёт в сообщении.

use std::fmt;

/// Контексты отказов по источнику; деталь — в сообщении.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsecaseError {
    /// Доска задач (чтение строк, мутации носителя).
    Board(String),
    /// Исполнитель сессий (опенкод).
    Session(String),
    /// Транспортный отказ до HTTP-ответа исполнителя (#1980): обрыв
    /// соединения, таймаут установки, сброс. Отличается от `Session`
    /// (логический отказ полученного ответа) — только этот класс идут
    /// в громкость потерь работы и контрольное чтение перед повтором.
    ExecutorTransport(String),
    /// Префлайт спавна отказал (#2519, UC-1): opencode serve не видит
    /// авторизацию uwuwu MCP для директории создаваемой сессии
    /// (needs_auth/failed/disabled/pending дольше бюджета опроса/
    /// записи нет). Сессия не создавалась, prompt не доставлялся —
    /// класс hold'а: plain-спавн ретраится следующим тиком без
    /// actions_failed и без зарядки луп-гварда, respawn откатывает
    /// гвард. Не-2xx самой пробы сюда НЕ попадает (громкий Session).
    McpPreflight(String),
    /// PR-шлюз (пробы/мерж).
    Pr(String),
    /// Проба PR не состоялась по инфраструктурной причине (#2466):
    /// сеть/таймаут/тело ответа, HTTP 401/403/429/5xx и прочие не-2xx
    /// не-404, rate-limit тексты gherr. Состояние PR неизвестно —
    /// в отличие от `Pr` (definitive-вердикт о PR или malformed-ответ
    /// адаптера) строка не отбивается в работу: эпизодная публикация
    /// в delivery, следующий тик повторит пробу.
    PrTransient(String),
    /// Merge-API отказал гонкой уже идущего мержа (#2631): GitHub HTTP
    /// 405 «Merge already in progress». В отличие от `PrTransient`
    /// (неизвестное состояние пробы) это исход самого merge-вызова:
    /// диспозицию решает перепроба в automerge — Open/PrTransient без
    /// bounce (ожидание), прочие исходы — bounce с исходной причиной.
    /// Display — как у `Pr` («pr: …»): текст bounce при попадании в
    /// bounce-руку байт-в-байт прежний.
    PrMergeInProgress(String),
    /// Персистентное состояние тика.
    State(String),
    /// Telegram Bot API (сигнализация [notify], #1150).
    Telegram(String),
    /// Исполнитель отказал в доставке: сессии нет или она недоставляема
    /// (dead-session класс, #1288) — финальная, не временная: ретрай той
    /// же сессии бессмысленен, маршрут — resurrection/парковка.
    SessionNotFound(String),
    /// Blob-канал (#1292): отказ S3-носителя (сеть/статус) или ввода.
    Blob(String),
    /// Файл превышает потолок blob-канала (20 MiB, прецедент UC-06).
    BlobTooBig(String),
    /// Blob-канал не сконфигурирован: не заданы env `UWUWU_S3_*` (#1292).
    BlobNotConfigured(String),
    /// Дедуп-ключ blob не прошёл доменный гард `BlobKey` (#1292).
    BlobBadKey(String),
    /// Append в несуществующий док (#1613): запрет создания в писателе —
    /// append дописывает живой носитель, создание — только docs_write.
    /// Финальный, не временный: ретрай той же строкой бессмысленен.
    AppendMissing(String),
    /// Удаление дока: файла нет в живом чтении — бэкап и мутация не делаются.
    DocAbsent(String),
    /// Удаление дока: источник чтения не доказал содержимое и blob SHA.
    DocReadFailed(String),
    /// Удаление дока: бэкап не состоялся — мутация запрещена.
    BackupFailed(String),
    /// Ожидаемый sha клиента не совпал с живым снимком (#2414): мутация
    /// не начата — ни бэкапа, ни записи.
    DocConflict(String),
    /// Дословный отказ доменного гарда записи (#2614): сообщение уже
    /// несёт форму `refused: …` для MCP-квитанции, префикс не добавляется.
    DocRefused(String),
    /// Удаление дока: ref изменился между чтением и коммитом (#1653).
    RaceRef(String),
    /// Удаление дока (#1697): файла уже нет в дереве коммита, с которым
    /// строилось удаление, — конкурент удалил его. Повтор не требуется.
    DocAbsentAtRef(String),
    /// Удаление дока (#1697): дерево коммита недоступно для проверки
    /// версии (статус, усечение, битый ответ, транспорт). Какой-либо
    /// мутации этим вердиктом не обещаем: ответ мог потеряться после PATCH.
    PrecheckUnavailable(String),
    /// Хранилище секретов (#1892) не сконфигурировано: нет секции
    /// `[secrets]` в загружаемом конфиге сервера.
    SecretsNotConfigured(String),
    /// Проект вызова не присутствует в `[[project]]` загруженного
    /// конфига: бакета для него нет, запись молча не создаётся.
    SecretUnknownProject(String),
    /// Ключ секрета не прошёл доменный гард `SecretKey` (#1892).
    SecretBadKey(String),
    /// Файл хранилища секретов не открылся (#2507): стор недоступен
    /// целиком — отдельный класс отказа для REST-маппинга (503),
    /// деталь без значения.
    SecretsBroken(String),
    /// Ключ отсутствует в проекте (#2507): запись «не менять значение»
    /// и reveal несуществующего секрета — клиентская ошибка 404,
    /// текст несёт project/key, не значение.
    SecretAbsent(String),
    /// Носитель хранилища секретов отказал (#1892): деталь без значения.
    SecretIo(String),
    /// Эмбеддинг-маршрут упёрся в лимиты провайдера (HTTP 429, #1363):
    /// временная — ретрай осмыслен в том же часу; бэкофф из RetryInfo.
    RateLimited {
        service: String,
        retry_after_secs: Option<u64>,
    },
}

impl fmt::Display for UsecaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Board(m) => write!(f, "board: {m}"),
            Self::Session(m) => write!(f, "session: {m}"),
            Self::ExecutorTransport(m) => write!(f, "executor transport: {m}"),
            Self::McpPreflight(m) => write!(f, "mcp preflight: {m}"),
            Self::Pr(m) => write!(f, "pr: {m}"),
            Self::PrTransient(m) => write!(f, "pr: {m}"),
            Self::PrMergeInProgress(m) => write!(f, "pr: {m}"),
            Self::State(m) => write!(f, "state: {m}"),
            Self::Telegram(m) => write!(f, "telegram: {m}"),
            Self::SessionNotFound(m) => write!(f, "session not found (dead-session): {m}"),
            Self::Blob(m) => write!(f, "blob: {m}"),
            Self::BlobTooBig(m) => write!(f, "blob too big: {m}"),
            Self::BlobNotConfigured(m) => write!(f, "blob is not configured: {m}"),
            Self::BlobBadKey(m) => write!(f, "blob bad key: {m}"),
            Self::AppendMissing(m) => write!(f, "append target missing: {m}"),
            Self::DocAbsent(m) => write!(f, "doc absent: {m}"),
            Self::DocReadFailed(m) => write!(f, "doc read failed: {m}"),
            Self::DocConflict(m) => write!(f, "doc conflict: {m}"),
            Self::DocRefused(m) => write!(f, "{m}"),
            Self::BackupFailed(m) => write!(f, "backup failed: {m}"),
            Self::RaceRef(m) => write!(f, "competing ref: {m}"),
            Self::DocAbsentAtRef(m) => write!(f, "doc absent at ref: {m}"),
            Self::PrecheckUnavailable(m) => write!(f, "precheck unavailable: {m}"),
            Self::SecretsNotConfigured(m) => write!(f, "secrets are not configured: {m}"),
            Self::SecretUnknownProject(m) => write!(f, "secret unknown project: {m}"),
            Self::SecretBadKey(m) => write!(f, "secret bad key: {m}"),
            Self::SecretsBroken(m) => write!(f, "secrets store unavailable: {m}"),
            Self::SecretAbsent(m) => write!(f, "secret absent: {m}"),
            Self::SecretIo(m) => write!(f, "secret store: {m}"),
            Self::RateLimited {
                service,
                retry_after_secs,
            } => match retry_after_secs {
                Some(s) => write!(
                    f,
                    "{service}: rate limited, retry after {s}s ({})",
                    humanize_retry_secs(*s)
                ),
                None => write!(f, "{service}: rate limited"),
            },
        }
    }
}

/// Человекочитаемая длительность retry-after (#1473, срез В): сырые секунды
/// остаются машинным контрактом, добавка — чтобы агент видел масштаб отказа
/// («суточный, не мгновенный») без календарной математики и clock-проводки.
pub fn humanize_retry_secs(secs: u64) -> String {
    let mins = secs / 60;
    if mins < 60 {
        format!("≈{mins} мин")
    } else {
        let hours = mins / 60;
        let rest = mins % 60;
        if rest == 0 {
            format!("≈{hours} ч")
        } else {
            format!("≈{hours} ч {rest} мин")
        }
    }
}

impl UsecaseError {
    /// Транспортный класс (#1980): потеря работы, для которой повтор
    /// мутации без контрольного чтения недопустим (ADR-093).
    pub fn is_executor_transport(&self) -> bool {
        matches!(self, Self::ExecutorTransport(_))
    }

    /// Инфраструктурный отказ пробы PR (#2466): состояние PR неизвестно,
    /// bounce строки в работу не положен — эпизодная публикация одного
    /// комментария, строка остаётся в Review до следующего тика.
    pub fn is_pr_transient(&self) -> bool {
        matches!(self, Self::PrTransient(_))
    }

    /// Гонка уже идущего мержа на merge-API (#2631): класс присвоен
    /// чистой классификацией на границе GitHub-адаптера (HTTP 405 +
    /// сообщение), не подстрокой в потребителе.
    pub fn is_pr_merge_in_progress(&self) -> bool {
        matches!(self, Self::PrMergeInProgress(_))
    }

    /// Hold-отказ префлайта спавна (#2519): ход не стартовал, сессия не
    /// создавалась — тик держит строку холдом (ретрай следующим тиком),
    /// а не провалом действия.
    pub fn is_mcp_preflight(&self) -> bool {
        matches!(self, Self::McpPreflight(_))
    }

    /// Провайдер отклонил ход по лимиту (#2738): шлюз опенкода несёт
    /// HTTP-статус в тексте Session-ошибки («HTTP 429 Too Many
    /// Requests») — классификатор фолбэка алиаса на границе спавна.
    /// Транспорт исполнителя сюда не входит: фолбэк-модель того же
    /// шлюза не спасёт.
    pub fn is_rate_limited(&self) -> bool {
        let msg = match self {
            Self::Session(m) | Self::SessionNotFound(m) => m.to_lowercase(),
            _ => return false,
        };
        msg.contains("429") || msg.contains("too many requests")
    }
}

impl std::error::Error for UsecaseError {}

pub type UsecaseResult<T> = Result<T, UsecaseError>;

/// Отказ чтения (MCP-вьюхи): нет такой доски/дока — честное «не найдено»,
/// транспортные отказы — контекст источника. Нейтральный дом: тип общий
/// для вьюх задач и целей, не собственность неймспейса tasks (#1216).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewError {
    NotFound(String),
    /// Один номер указывает на несколько строк разных issue-пространств
    /// (#1812): адресация по номеру неоднозначна, мутация отвергнута до записи.
    Ambiguous(String),
    Source(UsecaseError),
}

impl From<UsecaseError> for ViewError {
    fn from(e: UsecaseError) -> Self {
        Self::Source(e)
    }
}

impl std::fmt::Display for ViewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(what) => write!(f, "not found: {what}"),
            Self::Ambiguous(what) => write!(f, "ambiguous row address: {what}"),
            Self::Source(e) => write!(f, "{e}"),
        }
    }
}

/// Отмена запроса по statement timeout (SQLSTATE 57014, uwuwu#3297):
/// текст ошибки db-слоя несёт `SqlState(E57014)` либо сообщение сервера.
pub fn statement_timeout_hit(error: &UsecaseError) -> bool {
    matches!(error, UsecaseError::State(_)) && {
        let text = error.to_string();
        text.contains("SqlState(E57014)") || text.contains("due to statement timeout")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limited_display_carries_human_duration() {
        let err = UsecaseError::RateLimited {
            service: "gemini-embeddings".into(),
            retry_after_secs: Some(73370),
        };
        let text = err.to_string();
        assert!(
            text.contains("73370s") && text.contains("≈20 ч 22 мин"),
            "сырые секунды + человекочитаемая длительность, факт: {text}"
        );
    }

    #[test]
    fn rate_limited_display_formats_durations() {
        let fmt = |secs| {
            UsecaseError::RateLimited {
                service: "s".into(),
                retry_after_secs: Some(secs),
            }
            .to_string()
        };
        assert!(fmt(30508).contains("≈8 ч 28 мин"), "{}", fmt(30508));
        assert!(fmt(7200).contains("≈2 ч"), "{}", fmt(7200));
        assert!(fmt(2700).contains("≈45 мин"), "{}", fmt(2700));
    }

    #[test]
    fn rate_limited_without_retry_info_stays_unadorned() {
        let err = UsecaseError::RateLimited {
            service: "gemini-embeddings".into(),
            retry_after_secs: None,
        };
        assert_eq!(err.to_string(), "gemini-embeddings: rate limited");
    }
}
