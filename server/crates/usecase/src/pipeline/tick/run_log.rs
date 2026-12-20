use super::*;

impl TickUseCase {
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
            held_mcp_preflight = out.held_mcp_preflight,
            stall_pings = out.stall_pings,
            soft_pings = out.soft_pings,
            soft_pings_deferred = out.soft_pings_deferred,
            stall_flagged = out.stall_flagged,
            turn_returned = out.turn_returned,
            compaction_running = out.compaction_running,
            limit_paused = out.limit_paused,
            live_job_suppressed = out.live_job_suppressed,
            review_flagged = out.review_flagged,
            tester_gate_flagged = out.tester_gate_flagged,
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
