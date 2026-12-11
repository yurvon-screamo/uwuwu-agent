use super::*;
use crate::ports::SessionInfo;

pub(crate) struct RunScan {
    pub(super) per_exec: Vec<(String, UsecaseResult<Vec<SessionInfo>>)>,
    pub(super) scan: Vec<SessionInfo>,
    pub(super) sight_by_executor: HashMap<String, Option<Vec<SessionSighting>>>,
    pub(super) any_ok: bool,
    pub(super) fallback_active: usize,
}

impl TickUseCase {
    pub(crate) async fn run_read_boards<'a>(
        &self,
        plan: &'a TickPlan,
        out: &mut TickOutcome,
    ) -> UsecaseResult<Vec<(&'a BoardPlan, Vec<Task>)>> {
        let mut boards = Vec::with_capacity(plan.boards.len());
        for board in &plan.boards {
            // Изоляция фейла доски (#1503): 502 одной доски не роняет тик —
            // её строки пропускаются до следующего прохода (poll 180 c),
            // транспортный ретрай нижнего уровня уже стоит (#1330).
            // Прецеденты деградации: enrich.failed (#1163), analyst
            // board_failed; полный отказ — гард ниже.
            let tasks = match self.board.read_board(&board.board).await {
                Ok(tasks) => tasks,
                Err(e) => {
                    out.boards_failed.push(board.board.clone());
                    tracing::warn!(
                        event = "board.read_failed",
                        board = %board.board,
                        error = %e,
                        "Снапшот доски не прочитан — строки пропущены до следующего тика"
                    );
                    continue;
                }
            };
            out.rows_total += tasks.len();
            boards.push((board, tasks));
        }
        // Гвард полного отказа (#1503): не прочитана ни одна доска плана —
        // tick.failed как раньше, изоляция не маскирует отказ «успешным»
        // пустым тиком. Ошибка называет весь состав упавших досок.
        if boards.is_empty() && !plan.boards.is_empty() {
            return Err(UsecaseError::Board(format!(
                "все доски плана не прочитаны: {}",
                out.boards_failed.join(", ")
            )));
        }
        Ok(boards)
    }

    pub(crate) async fn run_enrich(&self, boards: &mut [(&BoardPlan, Vec<Task>)]) -> HashSet<u64> {
        let mut enrich_failed: HashSet<u64> = HashSet::new();
        for (bp, tasks) in boards.iter_mut() {
            for t in tasks.iter_mut() {
                // stage-строки (wakeup/needs_spawn) + Review-строки
                // (автомерж: PR/ветка — глобальные поля, без enrichment
                // автомерж слеп — PR #338/#339 висели немержеными)
                if t.stage_slot().is_some() || t.status() == Status::UserReview {
                    match self.board.issue_fields(t.number()).await {
                        Ok(f) => t.apply_fields(f),
                        Err(e) => {
                            tracing::warn!(
                                event = "enrich.failed",
                                number = t.number(),
                                error = %e,
                                "issue_fields enrichment — строка пропущена до следующего тика"
                            );
                            enrich_failed.insert(t.number());
                        }
                    }
                }
            }
            let _ = bp;
        }
        enrich_failed
    }

    pub(crate) async fn run_scan(
        &self,
        boards: &[(&BoardPlan, Vec<Task>)],
        out: &mut TickOutcome,
    ) -> RunScan {
        let per_exec = self.sessions.list_sessions_per_executor().await;
        // Контракт слияния — одна точка с роутером (router::merge_reachable,
        // ревью #1450): extend живых + имена отказных с warn по каждому.
        let (scan, executors_failed) = crate::router::merge_reachable(&per_exec);
        out.executors_failed = executors_failed;
        // Пер-проектное зрение: слепки по исполнителям, доска получает свой
        let mut sight_by_executor: HashMap<String, Option<Vec<SessionSighting>>> = HashMap::new();
        for (name, r) in &per_exec {
            let list = r.as_ref().ok().map(|sessions| {
                sessions
                    .iter()
                    .map(|s| SessionSighting {
                        id: s.id.clone(),
                        directory: s.directory.clone(),
                        agent: s.agent.clone(),
                        outcome: s.outcome.clone(),
                        updated_ms: s.updated_ms,
                    })
                    .collect()
            });
            sight_by_executor.insert(name.clone(), list);
        }
        let mut fallback_active = 0usize;
        // Статусный фолбэк — только при ПОЛНОМ отказе всех исполнителей
        // (#1450): пустой union при живых исполнителях — это «слотов нет»,
        // а не «зрения нет».
        let any_ok = per_exec.iter().any(|(_, r)| r.is_ok());
        if !any_ok {
            for (_, tasks) in boards.iter() {
                for t in tasks.iter() {
                    if t.status().is_active() {
                        fallback_active += 1; // сессионные и кандидаты — консервативно
                    }
                }
            }
        }
        RunScan {
            per_exec,
            scan,
            sight_by_executor,
            any_ok,
            fallback_active,
        }
    }

    pub(crate) fn run_finish(&self, out: &TickOutcome, plan: &TickPlan) {
        if let Err(e) = self.state.save() {
            tracing::error!(event = "state.save_failed", error = %e, "Failed to save tick state");
        }
        // Полоса отказов пробы за тик — одно громкое событие деградации
        // (массовый Err = класс гейт-окна #1160); обработка строк при этом
        // не останавливалась — изоляция построчная (#1281).
        if out.probe_failed >= crate::runtime_values::probe_degrade_min_rows() {
            tracing::error!(
                event = "stall.probe_degraded",
                probe_failed = out.probe_failed,
                "Проба активности исполнителя деградировала: массовый отказ сталл-проб — вердикты тишины недостоверны"
            );
        }
        tracing::info!(
            event = "tick.completed",
            rows = out.rows_total,
            spawns = out.spawns_done,
            held_cup = out.held_cup,
            sessions_busy = out.sessions_busy,
            preempts = out.preempts,
            peak_aborts = out.peak_aborts,
            deferred_peak = out.deferred_peak,
            wakeups = out.wakeups,
            wakeups_deferred = out.wakeups_deferred,
            lost_deferred = out.lost_deferred,
            automerge_accepted = out.automerge_accepted,
            automerge_bounced = out.automerge_bounced,
            held_live = out.held_live,
            stall_pings = out.stall_pings,
            soft_pings = out.soft_pings,
            soft_pings_deferred = out.soft_pings_deferred,
            stall_flagged = out.stall_flagged,
            compaction_running = out.compaction_running,
            limit_paused = out.limit_paused,
            live_job_suppressed = out.live_job_suppressed,
            review_flagged = out.review_flagged,
            classes_conflict = out.classes_conflict,
            session_lost_flagged = out.session_lost_flagged,
            observed = out.observed,
            spawns_allowed = out.spawns_allowed,
            enrich_skipped = out.enrich_skipped,
            probe_failed = out.probe_failed,
            questions_delivered = out.questions_delivered,
            questions_deferred = out.questions_deferred,
            questions_order_deferred = out.questions_order_deferred,
            questions_unanswered = out.questions_unanswered,
            answers_delivered = out.answers_delivered,
            answers_deferred = out.answers_deferred,
            answers_order_deferred = out.answers_order_deferred,
            questions_status_moved = out.questions_status_moved,
            questions_inputs_stale = out.questions_inputs_stale,
            stall_question_pending = out.stall_question_pending,
            mode = ?plan.mode,
            failed = out.actions_failed,
            "Tick completed"
        );
    }
}
