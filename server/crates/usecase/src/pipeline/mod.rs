//! Конвейер: тик (tick), действия (actions), аналитика (#1135), дример.

pub mod actions;
pub mod analyst;
pub mod analyst_review;
mod class_guard;
#[cfg(test)]
mod class_guard_tests;
mod compact_pass;
#[cfg(test)]
mod cup_pins_tests;
#[cfg(test)]
pub(crate) mod degraded_list_support;
#[cfg(test)]
mod degraded_list_tests;
mod dev_boundary;
mod dev_gate;
mod dev_steps;
mod dev_tail;
pub mod dreamer;
pub mod env_gc;
#[cfg(test)]
mod env_gc_tests;
pub mod executor;
pub mod incident;
#[cfg(test)]
mod prompt_carrier_tests;
mod questions;
#[cfg(test)]
mod spawn_carrier_tests;
mod stage_transition;
mod stall_action;
mod stall_gates;
mod stall_pass;
pub mod sweeper;
#[cfg(test)]
mod sweeper_tests;
pub mod tick;
#[cfg(test)]
pub(crate) mod tick_tests;

pub use actions::STAGE_PROMPTS;
pub use analyst::{AnalystBoard, AnalystUseCase, ANALYST_WAVE_MARKER};
pub use analyst_review::{AnalystReviewUseCase, ANALYST_REVIEW_WAVE_MARKER};
pub use dreamer::{DreamerBoard, DreamerUseCase, TaskDreamerDeps, TASK_DREAM_RETENTION_MS};
pub use questions::QUESTION_PROMPT_MARKER;
pub use tick::{BoardPlan, Mode, TickOutcome, TickPlan, TickUseCase};
