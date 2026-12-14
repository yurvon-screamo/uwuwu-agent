//! Типы метаданных вложений (#2374): состояние и строка таблицы.
//! Отдельный модуль — размерный канон (файл дела ≤ 200 строк).

use uwuwu_domain::AttachmentId;

/// Состояние жизненного цикла: `pending` — резерв до confirm (вечный
/// URL отдаёт 404 в обоих состояниях объекта), `ready` — байты на месте
/// и размер известен.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentState {
    Pending,
    Ready,
}

impl AttachmentState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Ready => "ready",
        }
    }
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "pending" => Some(Self::Pending),
            "ready" => Some(Self::Ready),
            _ => None,
        }
    }
}

/// Строка метаданных вложения (байты живут в объектном носителе).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentMeta {
    pub id: AttachmentId,
    pub blob_key: String,
    pub project: String,
    pub task_number: Option<i64>,
    pub comment_id: Option<i64>,
    pub filename: String,
    pub content_type: String,
    pub size: Option<u64>,
    pub sha256: Option<String>,
    pub state: AttachmentState,
    pub created_by: String,
    pub created_ms: Option<i64>,
}

impl AttachmentMeta {
    pub fn is_free(&self) -> bool {
        self.task_number.is_none() && self.comment_id.is_none()
    }

    /// Кандидат GC (#2484): старше порога И (висячее — без задачи и
    /// комментария, в любом состоянии — ИЛИ `pending` — резерв без
    /// confirm, чья строка привязки видимого контента не несёт).
    /// Готовое связанное вложение не тронуто никогда.
    pub fn is_gc_candidate(&self, cutoff_ms: i64) -> bool {
        self.created_ms.is_some_and(|created| created < cutoff_ms)
            && (self.is_free() || self.state == AttachmentState::Pending)
    }
}
