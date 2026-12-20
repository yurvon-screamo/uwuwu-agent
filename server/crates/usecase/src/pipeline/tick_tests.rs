//! Юнит-тесты тика на in-memory фейках портов (тест-стратегия L2:
//! юзкейсы — с фейками, без сети/досок).
//!
//! Структура (#1864): `kit` — фейки, `fixtures` — билдеры,
//! `harness`/`role_harness` — общие харнесы, остальные модули — сцены
//! по контурам тика. Новые сцены ложатся в модуль своего контура.

use crate::pipeline::analyst::{AnalystBoard, AnalystUseCase};
use crate::pipeline::analyst_review::AnalystReviewUseCase;
use crate::pipeline::dreamer::DreamerUseCase;
use crate::pipeline::tick::{BoardPlan, Mode, TickOutcome, TickUseCase};
use crate::ports::{
    AgentSessionGateway, Clock, CommentRef, DreamerMark, PrState, TaskBoardRepo, TickStateStore,
};
use crate::router::SessionRouter;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use uwuwu_domain::{
    Agent, AgentSlot, BranchName, PeakWindow, PrUrl, Priority, Slot, Status, Task, TaskFields,
    UtcMinute,
};

mod automerge;
mod automerge_closed;
mod class_pair;
mod compaction;
mod cup;
mod degraded;
mod delivery_pair;
mod delivery_pair_mark;
mod delivery_pair_reentry;
mod dev_boundary;
mod echo_role_mixed_tests;
mod echo_role_slots_tests;
mod echo_role_tests;
mod fixtures;
mod harness;
mod kit;
mod limit;
mod loss;
mod lost;
mod master_ci;
mod pass_analyst;
mod pass_compact;
mod pass_dreamer;
mod pass_dreamer_task;
mod pass_reviewer;
mod peak;
mod questions;
mod rate_limit;
mod rate_limit_ttl;
mod reentry;
mod role_harness;
mod rounds;
mod run;
mod spawn;
mod stall;
mod stall_jobs;
mod stall_turn_edges;
mod tester_gate;
mod tester_gate_extra;
mod wake;

use self::fixtures::*;
use self::harness::*;
pub(crate) use self::harness::{board_with_rows, empty_tick_state, gateway_with_busy_sessions};
use self::kit::*;
pub(crate) use self::kit::{FixedClock, MemState};
use self::role_harness::*;
