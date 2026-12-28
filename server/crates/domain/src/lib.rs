//! uwuwu-domain: агрегаты и инварианты контура uwuwu (hub#1133).
//! Самый внутренний слой: ноль зависимостей — ни инфры, ни юзкейсов.
//! Канон имён — доменное знание (`Agent::name`, #2425; имена статусов
//! и матрица переходов — `status.rs`, #2608). Значения времени/
//! идентификаторов — value-типы здесь; источники (часы, сеть, ФС) —
//! порты юзкейс-слоя.

mod agent;
mod agent_names;
mod blob;
mod budget;
mod channel;
mod cron;
mod fast_pair;
mod guard;
mod pipeline;
mod project;
mod question;
mod secret;
mod status;
mod status_names;
mod status_predicates;
mod task;
mod task_type;

pub use agent::{Agent, AgentSlot, ModelRef, SpawnModel};
pub use blob::{AttachmentId, BlobKey};
pub use budget::{BudgetVerdict, SpawnBudget};
pub use channel::CommentChannel;
pub use cron::{
    civil_from_days, jst_fields, CronField, CronMaster, CronSchedule, CronValues, IntervalMinutes,
    JstDate, JstTime, Schedule,
};
pub use fast_pair::{has_stage_session, is_fast_row};
pub use guard::{sighting_is_live, sighting_known, spawn_guard, SessionSighting, SpawnGuard};
pub use project::{Goal, Persona, Project, ProjectName};
pub use question::{AnswerBy, QuestionRole, QuestionState, TransitionError, UnansweredReason};
pub use secret::{secret_ref, SecretEntry, SecretKey, SecretValue, SECRET_KEY_MAX_CHARS};
pub use status::{PrimaryAction, SilentCloseProbe, CLOSE_REFUSAL_MARK, REVIEW_REFUSAL_MARK};
pub use task::{
    compose_body, split_body, BranchName, PrUrl, SessionRef, Slot, Status, Task, TaskFields, Vcs,
};
pub use task::{Complexity, Depth, Priority};
pub use task_type::TaskType;

// внутренние виды расписания — параметр Schedule::new (парсер юзкейс-слоя)
pub use cron::ScheduleKind;
pub use pipeline::{
    awaits, can_preempt, decide, gate, gate_with_high_bypass, is_continuation, review_round_step,
    Action, Awaits, Gate, LoopOutcome, PeakWindow, ReviewRoundStep, ReviewVerdict, SpawnLoop,
    SpawnPolicy, UtcMinute,
};
