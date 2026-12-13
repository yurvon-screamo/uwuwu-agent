//! Write-юзкейсы задач: create/edit/claim/comment/close/body.
//! Канон cli: тайтл уникален на доске, create идемпотентен по тайтлу,
//! fm ≡ поля (двойная запись держится портом), комменты — issue comments.

use crate::error::{UsecaseError, UsecaseResult};
use crate::naming;
use crate::ports::{
    Clock, CommentChannel, CommentRef, IssueFieldStore, PostedComment, StatusDelivery,
    TaskBoardRepo, TickStateStore,
};
use crate::tasks::embedded_card;
use crate::tasks::md_section;
use async_trait::async_trait;
use std::sync::Arc;
#[cfg(test)]
use uwuwu_domain::TaskType;
use uwuwu_domain::{Depth, ReviewVerdict, Slot, Status, Task};
mod body;
mod canon;
mod classguard;
mod comment;
mod create;
mod edit;
mod expectations;
mod guards;
mod header;
mod section;
mod shrink;
mod tail;
mod title;
mod types;
mod verify;

pub(crate) use body::render_create_body;
pub(crate) use expectations::EditExpectations;
pub(crate) use guards::{verifiable_current, GuardView};
pub(crate) use header::strip_task_get_header;
#[cfg(test)]
pub(crate) use shrink::{radical_shrink, section_guard_floor};
pub(crate) use shrink::{shrink_guard, ShrinkMeasures};
pub(crate) use tail::{comments_tail_starts_at, strip_comments_tail};
pub use types::{
    BodyWriteReceipt, CreateReceipt, EditReceipt, NewTask, SectionAction, SectionEditReport,
    SectionWrite, TaskPatch,
};
pub(crate) use verify::{verify_carrier, Delivery};

#[async_trait]
pub trait TaskWriter: Send + Sync {
    /// Создание: Analys (create-дефолт #1135), лейбл proj:<project>,
    /// fm-скелет; дубль тайтла — ошибка.
    async fn create(&self, project: &str, spec: NewTask) -> UsecaseResult<CreateReceipt>;
    /// Правка: статус/ветка/PR/приоритет/тайтл/тип (статус — поле доски,
    /// ветка/PR/приоритет — нативные поля issue, тип — нативный issue
    /// Type #1271, тайтл — rename). Статусная запись возвращает честную
    /// квитанцию подтверждения носителем (#1437).
    async fn edit(
        &self,
        project: &str,
        number: u64,
        patch: TaskPatch,
    ) -> UsecaseResult<EditReceipt>;
    /// Заявка сессии в слот (dev — по умолчанию).
    async fn claim(&self, number: u64, session: &str, slot: Option<Slot>) -> UsecaseResult<()>;
    /// Коммент (reply — цитатный якорь); квитанция несёт три
    /// идентичности поста (#2270).
    async fn comment(
        &self,
        number: u64,
        text: &str,
        reply_to: Option<&str>,
    ) -> UsecaseResult<PostedComment>;
    /// Коммент с каналом (#2399 UC-4): явный канал или вывод по роли
    /// сессии/`reply_to`. Дефолт делегирует `comment` (канальные
    /// адаптеры переопределяют в TaskWriteUseCase).
    async fn comment_in_channel(
        &self,
        number: u64,
        text: &str,
        reply_to: Option<&str>,
        _channel: Option<CommentChannel>,
        _session: Option<&str>,
    ) -> UsecaseResult<PostedComment> {
        self.comment(number, text, reply_to).await
    }
    /// Закрытие: Status=Done + issue closed (reason: completed|not_planned).
    /// Доска строки резолвится по всему конфигу (мультиборд, #1135).
    async fn close(&self, number: u64, not_planned: bool) -> UsecaseResult<()>;
    /// Полная замена тела (fm и дисплей-шапка task_get на границе
    /// срезаются — тела без fm, поля нативные и от тела не зависят);
    /// возвращает честную квитанцию: контрольное чтение носителя после
    /// записи (#1331) — hash/size от прочитанного, либо verified=false.
    /// None — параметр body отсутствует: громкий отказ с длиной текущего
    /// тела и рецептом хода (гард пустой записи #1572); явная пустая
    /// строка — осознанная очистка носителя.
    async fn set_body(
        &self,
        project: &str,
        number: u64,
        body_md: Option<&str>,
    ) -> UsecaseResult<BodyWriteReceipt>;
    /// Секционная правка тела (#1152): агент передаёт дельту секции, сервер
    /// собирает тело сам — большое тело не гоняется через контекст агента.
    /// Свежесть: base_hash (body_hash из fm task_get/квитанции) против
    /// текущего тела; мимо — громкий отказ с актуальным хэшем, записи нет
    /// (lost-update вместо молчаливого затирания; TOCTOU-окно сверка→PATCH
    /// неустранимо на GitHub Issues API — гран владельца). content None —
    /// громкий отказ с мерой секции (гард пустой записи #1572); явная
    /// пустая строка — осознанная очистка секции. Радикальное сжатие —
    /// отказ, осознанное сокращение — confirm (#1409).
    async fn set_body_section(
        &self,
        project: &str,
        number: u64,
        write: SectionWrite<'_>,
    ) -> UsecaseResult<SectionEditReport>;
}

pub struct TaskWriteUseCase {
    pub board: Arc<dyn TaskBoardRepo>,
    /// Нативные поля issue (ветка/PR/приоритет/сессии).
    pub fields: Arc<dyn IssueFieldStore>,
    /// карта проект → доска (мультипроектный конфиг).
    pub boards: Vec<(String, String)>,
    /// Штамп времени для реестра серверных постов (GC по возрасту).
    pub clock: Arc<dyn Clock>,
    /// Реестр «своих» комментов (self-эхо-фильтр #1204): MCP-посты маркируются.
    pub state: Arc<dyn TickStateStore>,
}

impl TaskWriteUseCase {
    fn board_of(&self, project: &str) -> String {
        self.boards
            .iter()
            .find(|(p, _)| p == project)
            .map(|(_, b)| b.clone())
            .unwrap_or_default()
    }
}

#[async_trait]
impl TaskWriter for TaskWriteUseCase {
    async fn create(&self, project: &str, spec: NewTask) -> UsecaseResult<CreateReceipt> {
        self.create_impl(project, spec).await
    }

    async fn edit(
        &self,
        project: &str,
        number: u64,
        patch: TaskPatch,
    ) -> UsecaseResult<EditReceipt> {
        self.edit_impl(project, number, patch).await
    }

    async fn claim(&self, number: u64, session: &str, slot: Option<Slot>) -> UsecaseResult<()> {
        let resolved = slot.unwrap_or(uwuwu_domain::Slot::Dev);
        self.board.set_session("", number, resolved, session).await
    }

    async fn comment(
        &self,
        number: u64,
        text: &str,
        reply_to: Option<&str>,
    ) -> UsecaseResult<PostedComment> {
        self.comment_verified(number, text, reply_to).await
    }

    async fn comment_in_channel(
        &self,
        number: u64,
        text: &str,
        reply_to: Option<&str>,
        channel: Option<CommentChannel>,
        session: Option<&str>,
    ) -> UsecaseResult<PostedComment> {
        self.comment_verified_channel(number, text, reply_to, channel, session)
            .await
    }

    async fn close(&self, number: u64, not_planned: bool) -> UsecaseResult<()> {
        // доска строки резолвится по всему конфигу (мультиборд, #1135):
        // вердикт аналитика «дубль/мусор → close» обязан работать на любой
        // доске волны, не только на первой (пин живого прогона).
        // Поиск — row_exists (носитель), не read_board (#1236): close
        // не тянет GraphQL-снапшот при исчерпанном GraphQL-бакете.
        // Предикат присутствия строки, не читаемости статуса (ревью 1
        // Common-2): строка без Status-поля/в лаге закрывается как прежде.
        for (_, board) in &self.boards {
            if self.board.row_exists(board, number).await? {
                self.board.set_status(board, number, Status::Done).await?;
                return self.board.close_issue_ext(number, not_planned).await;
            }
        }
        Err(UsecaseError::Board(format!(
            "row #{number} is not on the configured boards"
        )))
    }

    async fn set_body(
        &self,
        project: &str,
        number: u64,
        body_md: Option<&str>,
    ) -> UsecaseResult<BodyWriteReceipt> {
        self.set_body_impl(project, number, body_md).await
    }

    async fn set_body_section(
        &self,
        project: &str,
        number: u64,
        write: SectionWrite<'_>,
    ) -> UsecaseResult<SectionEditReport> {
        self.set_body_section_impl(project, number, write).await
    }
}

#[cfg(test)]
#[path = "write_tests.rs"]
mod tests;
