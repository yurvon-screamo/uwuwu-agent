use super::*;

impl TickUseCase {
    /// Плечо automerge: observe — probe-лог, live — счётчик мержей (#1848).
    pub(crate) async fn automerge_branch(
        &self,
        view: &RowView<'_>,
        effects: &mut RowEffects<'_>,
        task: &Task,
    ) -> UsecaseResult<()> {
        if view.plan.mode != Mode::Live {
            tracing::info!(
                event = "automerge.probe",
                number = task.number(),
                pr = task.pr().map(|u| u.as_str()).unwrap_or(""),
                "Automerge probe (observe)"
            );
            return Ok(());
        }
        let merged = match self.automerge(view.board, task, effects.out).await {
            Ok(merged) => merged,
            // Отказ пробы обрабатывается внутри automerge() bounce'ом
            // в In Progress (#2422) — сюда доходят только отказы записи
            // самого bounce; тихого «остаётся в Review» больше нет.
            Err(e) => return Err(self.log_action_failed(effects.out, task, e)),
        };
        // #2382: успешная проба (Ok шлюза любого исхода) закрывает эпизод —
        // следующий отказ с тем же ключом опубликуется снова.
        self.state.set_automerge_probe_episode(
            &view.board.board,
            task.number(),
            Some(String::new()),
        );
        if merged {
            effects.out.automerge_accepted += 1;
        }
        Ok(())
    }

    /// Единая Err-рука путей доставки стадии (#1288): SessionNotFound —
    /// dead-session класс, маршрутизация потери (`session_lost_pass`);
    /// прочие отказы — как раньше (лог, ретрай следующим тиком).
    #[allow(clippy::too_many_arguments)] // вердикт-проход: контекст строки+тики, прецедент stall_action
    pub(crate) async fn stage_delivery_err(
        &self,
        board: &BoardPlan,
        plan: &TickPlan,
        task: &Task,
        active_now: &mut usize,
        ctx: &RowContext<'_>,
        out: &mut TickOutcome,
        e: UsecaseError,
    ) {
        if !matches!(e, UsecaseError::SessionNotFound(_)) {
            out.actions_failed += 1;
            self.log_action_failed(out, task, e);
            return;
        }
        tracing::warn!(
            event = "delivery.session_lost",
            number = task.number(),
            error = %e,
            "Доставка в сессию стадии отклонена (dead-session) — маршрутизация потери"
        );
        match self
            .session_lost_pass(board, plan, task, *active_now, ctx, out)
            .await
        {
            Ok(LostAct::Respawned) => {
                out.spawns_done += 1;
                *active_now += 1;
            }
            Ok(LostAct::Escalated) => out.session_lost_flagged += 1,
            Ok(LostAct::Guarded) => out.held_live += 1,
            Ok(LostAct::GuardedBlind) => out.held_blind += 1,
            Ok(LostAct::Deferred) => out.lost_deferred += 1,
            // счётчик растёт внутри порога; либо луп-гвард сам эскалировал,
            // либо анти-ре-энтри отказ — исход учтён другими механизмами
            Ok(LostAct::Counted) => {}
            Err(e) => {
                out.actions_failed += 1;
                self.log_action_failed(out, task, e);
            }
        }
    }
}
