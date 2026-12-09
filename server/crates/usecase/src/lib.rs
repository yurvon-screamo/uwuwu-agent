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
pub mod runtime_cfg;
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
    blob_max_bytes, BlobPlace, BlobPutReceipt, BlobReserveReceipt, BlobStore, BlobUseCase,
    BLOB_PRESIGN_PUT_TTL_SECS, BLOB_PRESIGN_TTL_SECS,
};
pub use bots::{
    build_prompt, chunk_reply, classify_message, parse_bot_doc, parse_bot_doc_with_aliases,
    plan_action, BotStateStore, TelegramGateway, TgMessage, TgUpdate,
};
pub use crons::{
    cron_name, jst_stamp, parse_schedule_text, CronUseCase, FireOutcome, CRON_DIR,
    FIRE_SIGNAL_COOLDOWN_MS, RUN_SILENCE_MS,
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
    agent_name, complexity_name, parse_agent, parse_complexity, parse_complexity_strict,
    parse_priority, parse_status, parse_task_type, priority_name, schedule_label, slot_key,
    status_name, status_names, task_type_name, task_type_native_name, F_AUTOMERGE, F_COMPLEXITY,
    F_DIRECT, F_FACT_TRACK, F_PRIORITY, TASK_TYPES,
};
pub use pipeline::env_gc;
pub use pipeline::sweeper;
pub use pipeline::{
    executor::ExecutorLoudness, executor::EXECUTOR_UNAVAILABLE_COOLDOWN_MS,
    executor::EXECUTOR_UNAVAILABLE_THRESHOLD, executor::EXECUTOR_UNAVAILABLE_WINDOW_MS,
    incident::IncidentLoudness, incident::INCIDENT_COOLDOWN_MS, incident::INCIDENT_THRESHOLD,
    incident::INCIDENT_WINDOW_MS, AnalystBoard, AnalystReviewUseCase, AnalystUseCase, BoardPlan,
    DreamerUseCase, Mode, TickOutcome, TickPlan, TickUseCase, ANALYST_REVIEW_WAVE_MARKER,
    ANALYST_WAVE_MARKER, QUESTION_PROMPT_MARKER, STAGE_PROMPTS,
};
pub use ports::{
    AgentSessionGateway, AppendOutcome, AssistantReply, Clock, CommentRef, CronRow, CronRunTrack,
    CronStateStore, DocDeleteCommit, DocSnapshot, DreamerMark, FmMutator, IssueDigest,
    IssueFieldStore, IssueIndexSource, IssueView, Liveness, PostCheck, PrGateway, PrProbe, PrState,
    QuestionMutator, QuotaProbe, QuotaSnapshot, RowRef, SessionInfo, SessionSpec, StatusDelivery,
    TaskBoardRepo, TickStateStore, WikiRepo,
};
pub use router::SessionRouter;
pub use search::{SearchHit, SearchUseCase, SemanticBackend};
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
pub use tasks::views::{sanitize_slug, DocsView, PersonView, TaskView};
pub use tasks::write::{
    BodyWriteReceipt, EditReceipt, NewTask, SectionAction, SectionEditReport, SectionWrite,
    TaskPatch, TaskWriteUseCase, TaskWriter,
};
pub use tasks::{atx_heading_level, body_hash};
