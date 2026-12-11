//! uwuwu-usecase: оркестрация конвейера + инфра-порты + naming (маппинг
//! имён носителей). Структура крейта инкапсулирована: наружу — только
//! pub use из lib. Папки: pipeline/ (тик, действия, триаж, дример),
//! tasks/ (запись, вьюхи), crons/, search/.

mod attachment_guard;
pub mod blobs;
pub mod bots;
pub mod cron_journal;
mod crons;
pub mod docs_delete;
pub mod docs_grep;
mod error;
pub mod fm_guard;
mod fm_lite;
pub mod goals;
#[cfg(test)]
mod model_alias_map_tests;
mod model_aliases;
mod naming;
mod pipeline;
mod ports;
mod router;
#[cfg(test)]
mod router_tests;
pub mod runtime_values;
#[cfg(test)]
mod runtime_values_tests;
pub mod secrets;
pub use runtime_values::RuntimeValues;
mod search;
#[cfg(test)]
mod search_tests;
pub mod slug_guard;
#[cfg(test)]
mod slug_guard_tests;
#[cfg(test)]
mod spawn_model_tests;
pub mod spawn_models;
mod tasks;

pub use blobs::{
    BlobLimits, BlobPlace, BlobPutReceipt, BlobReserveReceipt, BlobStore, BlobUseCase,
};
pub use bots::{
    build_prompt, chunk_reply, classify_message, parse_bot_doc_with_aliases, plan_action,
    BotStateStore, TelegramGateway, TgMessage, TgUpdate,
};
pub use crons::{
    cron_name, jst_stamp, parse_master, parse_schedule_text, CronUseCase, FireOutcome,
};
pub use docs_delete::{
    DeleteGuard, DeleteReceipt, DeleteRefusal, DeleteRequest, DocsDeleteUseCase,
};
pub use docs_grep::{
    format_report, prefix_matches, BulkDoc, DocsGrepUseCase, GrepError, GrepHit, GrepReport,
    GrepRequest, DEFAULT_TOP, MAX_PATTERN_CHARS, MAX_TOP,
};
pub use error::{UsecaseError, UsecaseResult, ViewError};
pub use goals::{gist_of, Goal, GoalsRepo, GoalsView};
pub use model_aliases::{ModelAlias, ModelAliases};
pub use naming::{
    agent_name, complexity_name, depth_from_carrier, depth_name, parse_agent, parse_complexity,
    parse_complexity_strict, parse_depth, parse_depth_strict, parse_priority, parse_status,
    parse_task_type, parse_task_type_carrier, priority_name, schedule_label, slot_key, status_name,
    status_names, task_type_name, task_type_native_name, F_AUTOMERGE, F_COMPLEXITY, F_DEPTH,
    F_DIRECT, F_FACT_TRACK, F_PRIORITY, TASK_TYPES,
};
pub use pipeline::env_gc;
pub use pipeline::sweeper;
pub use pipeline::{
    executor::ExecutorLoudness, incident::IncidentLoudness, AnalystBoard, AnalystReviewUseCase,
    AnalystUseCase, BoardPlan, DreamerBoard, DreamerUseCase, Mode, TaskDreamerDeps, TickOutcome,
    TickPlan, TickUseCase, ANALYST_REVIEW_WAVE_MARKER, ANALYST_WAVE_MARKER, QUESTION_PROMPT_MARKER,
    STAGE_PROMPTS, TASK_DREAM_RETENTION_MS,
};
pub use ports::{
    AgentSessionGateway, AppendOutcome, AssistantReply, BodyEdit, BodyEdits, Clock, CommentRef,
    CommentsWindow, CronRow, CronRunTrack, CronStateStore, DocDeleteCommit, DocSnapshot,
    DreamerMark, FmMutator, IssueDigest, IssueFieldStore, IssueIndexSource, IssueView, Liveness,
    PostCheck, PostedComment, PrGateway, PrProbe, PrState, QuestionMutator, QuotaProbe,
    QuotaSnapshot, RowRef, SessionInfo, SessionSpec, StatusDelivery, TaskBoardRepo, TaskDream,
    TaskDreamerStore, TickStateStore, WikiRepo,
};
pub use router::SessionRouter;
pub use search::{SearchHit, SearchUseCase, SemanticBackend};
pub use secrets::{redact_values, SecretStore, SecretsUseCase};
pub use spawn_models::SpawnModels;
pub use tasks::board_status::{
    verify_attempts, BoardStatusRenameUseCase, BoardStatusRepo, RenameReport, StatusFieldImage,
    StatusOption, StatusPreImage, StatusPreImageStore,
};
pub use tasks::clean::{
    clean_batch_cap, CleanBoardRepo, CleanExecReport, CleanJournal, CleanJournalStore, CleanRow,
    CleanRowReport, CleanVerdict, IssueProbe, RowBinding, TaskCleanUseCase, UndoOutcome,
    UndoReport,
};
pub use tasks::questions::{
    AnswerRequest, AskRequest, QuestionRecord, QuestionStateWire, QuestionsUseCase,
    UnansweredReasonWire,
};
pub use tasks::views::{
    sanitize_slug, CardView, DocsView, PersonView, TaskView, COMMENTS_LIMIT_MAX,
    COMMENTS_WINDOW_CAP,
};
pub use tasks::write::{
    BodyWriteReceipt, CreateReceipt, EditReceipt, NewTask, SectionAction, SectionEditReport,
    SectionWrite, TaskPatch, TaskWriteUseCase, TaskWriter,
};
pub use tasks::{atx_heading_level, body_hash};
