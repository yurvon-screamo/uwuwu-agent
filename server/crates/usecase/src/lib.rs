//! uwuwu-usecase: оркестрация конвейера + инфра-порты + naming (маппинг
//! имён носителей). Структура крейта инкапсулирована: наружу — только
//! pub use из lib. Папки: pipeline/ (тик, действия, триаж, дример),
//! tasks/ (запись, вьюхи), crons/, search/.

mod analys_queue;
mod attachment_guard;
mod attachment_meta;
pub use analys_queue::{
    in_analys_queue, AnalysQueue, AnalysQueueBoard, AnalysQueueRow, AnalysQueueUseCase,
};
pub mod attachments;
mod attachments_gc;
mod attachments_link;
mod attachments_write;
pub mod blobs;
pub mod branch_probe;
pub mod compact;
pub mod cron_journal;
mod crons;
mod crons_write;
pub mod docs_delete;
pub mod docs_grep;
pub mod docs_ids;
pub mod docs_insert;
pub mod docs_write;
mod error;
pub mod fm_guard;
mod fm_lite;
pub mod goals;
#[cfg(any(test, feature = "test-support"))]
pub mod mem_secret_store;
#[cfg(test)]
mod model_alias_map_tests;
mod model_aliases;
mod naming;
mod pipeline;
mod ports;
mod ports_fast_pair;
mod pr_cache;
mod router;
#[cfg(test)]
mod router_tests;
pub mod runtime_values;
#[cfg(test)]
mod runtime_values_tests;
pub mod secrets;
mod secrets_upload;
mod secrets_upload_confirm;
#[cfg(any(test, feature = "test-support"))]
pub use mem_secret_store::MemSecretStore;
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

pub use attachments::{
    AttachmentGcReport, AttachmentMeta, AttachmentReceipt, AttachmentRepo,
    AttachmentReserveReceipt, AttachmentState, AttachmentUseCase,
};
pub use blobs::{
    BlobLimits, BlobPlace, BlobPutReceipt, BlobReserveReceipt, BlobStore, BlobStream, BlobUseCase,
};
pub use compact::{compact_verdict, CompactFacts, CompactPolicy, CompactVerdict};
pub use crons::{
    cron_name, jst_stamp, parse_master, parse_schedule_text, CronUseCase, FireOutcome,
};
pub use crons_write::{CronMasterPatch, CronMasterWrite, CronWriteError};
pub use docs_delete::{
    DeleteGuard, DeleteReceipt, DeleteRefusal, DeleteRequest, DocsDeleteUseCase,
};
pub use docs_grep::{
    format_report, prefix_matches, BulkDoc, DocsGrepUseCase, GrepError, GrepHit, GrepReport,
    GrepRequest, GrepSnapshot, DEFAULT_TOP, MAX_PATTERN_CHARS, MAX_TOP,
};
pub use docs_insert::{
    apply_insert, doc_hash40, duplicate_message, duplicate_worsening, outcome_of, plan_insert,
    DuplicateWorsening, IdClass, InsertOutcome, InsertPlan, InsertRefusal,
};
pub use docs_write::{DocsWriteError, DocsWriteUseCase, ExpectedSha, WriteOutcome, WriteRequest};
pub use error::{humanize_retry_secs, UsecaseError, UsecaseResult, ViewError};
pub use goals::{gist_of, Goal, GoalsRepo, GoalsView};
pub use model_aliases::{
    ModelAlias, ModelAliases, TEST_FIXTURE_COMMON_MODEL, TEST_FIXTURE_FLASH_MODEL,
    TEST_FIXTURE_SMART_MODEL,
};
pub use naming::{
    agent_name, channel_enum_list, channel_name, channel_of_actor_kind, complexity_name,
    depth_from_carrier, depth_name, parse_agent, parse_channel, parse_channel_strict,
    parse_complexity, parse_complexity_strict, parse_depth, parse_depth_strict, parse_priority,
    parse_status, parse_task_type, parse_task_type_carrier, priority_name, schedule_label,
    schedule_label_ru, slot_key, status_name, status_names, task_type_name, task_type_native_name,
    F_AUTOMERGE, F_COMPLEXITY, F_DEPTH, F_DIRECT, F_FACT_TRACK, F_PRIORITY, TASK_TYPES,
};
pub use pipeline::env_gc;
pub use pipeline::{
    executor::ExecutorLoudness, incident::IncidentLoudness, BoardPlan, DreamerBoard,
    DreamerUseCase, FastPairPolicy, Mode, TaskDreamerDeps, TickOutcome, TickPlan, TickUseCase,
    FAST_PAIR_DEV_MARKER, FAST_PAIR_REVIEW_MARKER, FAST_PAIR_ROLES, QUESTION_PROMPT_MARKER,
    STAGE_PROMPTS, TASK_DREAM_RETENTION_MS,
};
pub use ports::{
    comment_factory_client, comment_oauth_author, scoped_comment_transport, AgentSessionGateway,
    AppendOutcome, AssistantReply, BodyEdit, BodyEdits, BranchDelivery, BranchDeliveryProbe, Clock,
    CommentAuthor, CommentChannel, CommentRef, CommentsWindow, CronRow, CronRunTrack,
    CronStateStore, DeviceRoute, DeviceRouteSource, DocDeleteCommit, DocSnapshot, DreamerMark,
    FmMutator, IssueCommentDigest, IssueDigest, IssueFieldStore, IssueIndexSource, IssueStamp,
    IssueView, Liveness, MasterCiHead, MasterCiMark, MasterCiProbe, MasterCiVerdict,
    MasterCiVerdictMark, MasterRoleLookup, McpSurfaceOutcome, McpSurfaceStore, PostCheck,
    PostedComment, PrGateway, PrProbe, PrState, QuestionMutator, QuotaProbe, QuotaSnapshot, RowRef,
    SessionInfo, SessionOwner, SessionSpec, StatusDelivery, TaskBoardRepo, TaskDream,
    TaskDreamerStore, TickStateStore, TurnError, TurnProbe, WikiRepo, OWNER_ANSWER_RELAY_REF,
};
pub use ports_fast_pair::FastBatch;
pub use pr_cache::{CachedPrGateway, PR_CACHE_TTL, PR_PENDING_TTL};
pub use router::{Gateway, GatewayFactory, SessionRouter};
pub use search::{SearchHit, SearchUseCase, SemanticBackend};
pub use secrets::{redact_values, SecretStore, SecretsUseCase};
pub use secrets_upload::{SecretConfirmReceipt, SecretReserveReceipt};
pub use spawn_models::SpawnModels;
pub use tasks::questions::{
    AnswerRequest, AskRequest, QuestionRecord, QuestionStateWire, QuestionsUseCase,
    UnansweredReasonWire,
};
pub use tasks::views::{
    sanitize_slug, CardView, DocsView, PersonView, TaskView, COMMENTS_LIMIT_MAX,
    COMMENTS_WINDOW_CAP,
};
pub use tasks::write::{
    BodyWrite, BodyWriteReceipt, CreateReceipt, EditReceipt, NewTask, SectionAction,
    SectionEditReport, SectionWrite, TaskPatch, TaskWriteUseCase, TaskWriter,
};
pub use tasks::{atx_heading_level, body_hash};
