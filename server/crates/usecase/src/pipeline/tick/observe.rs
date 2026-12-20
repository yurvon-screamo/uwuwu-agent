use super::*;

impl TickUseCase {
    /// Плечо observe: стадийная сессия идёт через wakeup/сталл-проход,
    /// остальные awaits — наблюдаемый no-op.
    pub(crate) async fn observe_branch(
        &self,
        view: &RowView<'_>,
        effects: &mut RowEffects<'_>,
        task: &Task,
        awaits: Awaits,
    ) {
        if view.plan.mode == Mode::Live && awaits == Awaits::StageSession {
            self.observe_stage_session(
                view.board,
                view.plan,
                task,
                effects.active_now,
                view.ctx,
                effects.out,
            )
            .await;
        } else {
            effects.out.observed += 1;
        }
    }

    /// Плечо Observe стадии: будильник/респавн под политикой запуска
    /// (UC-05: пик держит не-high и будильник, и респавн; CUP держит
    /// респавн — как прямой спавн), при тишине — проход сталл-детекта.
    /// Респавн инкрементит active_now (фактический спавн в этом тике).
    /// Сбой логируется в outcome.
    pub(crate) async fn observe_stage_session(
        &self,
        board: &BoardPlan,
        plan: &TickPlan,
        task: &Task,
        active_now: &mut usize,
        ctx: &RowContext<'_>,
        out: &mut TickOutcome,
    ) {
        let wake_outcome = self
            .wakeup_if_fresh(board, plan.policy, task, *active_now, ctx, out)
            .await;
        // Streak 429-отказов доставки (#2739): повторные отказы
        // переведут актуализацию живой сессии на фолбэк алиаса.
        self.record_rate_limit_outcome(&board.board, task, &wake_outcome);
        match wake_outcome {
            Ok(WakeAct::Woke) => {
                out.wakeups += 1;
                // доставленный ход занимает слот капа в этом же тике (#1231)
                *active_now += 1;
                // доставка прошла — серия потерянных доставок прервана (#1288)
                self.state.clear_lost_session(&board.board, task.number());
            }
            Ok(WakeAct::Respawned) => {
                out.spawns_done += 1;
                *active_now += 1;
                // новая сессия в ячейке — счётчик прошлой сессии устарел
                self.state.clear_lost_session(&board.board, task.number());
            }
            Ok(WakeAct::Deferred) => out.wakeups_deferred += 1,
            Ok(WakeAct::Guarded) => out.held_live += 1,
            Ok(WakeAct::GuardedBlind) => out.held_blind += 1,
            Ok(WakeAct::None) => match self
                .stall_pass(
                    board,
                    task,
                    CupGate {
                        policy: plan.policy,
                        active_now: *active_now,
                    },
                    out,
                )
                .await
            {
                Ok(StallAct::None) => {}
                Ok(StallAct::Pinged) => out.stall_pings += 1,
                Ok(StallAct::SoftPinged) => {
                    out.soft_pings += 1;
                    // доставленный ход занимает слот капа в этом же тике
                    // (#1231 семантика общих счётчиков: без инкремента K
                    // idle-строк масс-сталла видят один снапшот и оверселят кап)
                    *active_now += 1;
                    // мягкий пинг доставлен — доставка в сессию работает (#1288)
                    self.state.clear_lost_session(&board.board, task.number());
                }
                Ok(StallAct::Deferred) => out.soft_pings_deferred += 1,
                Ok(StallAct::Flagged) => out.stall_flagged += 1,
                // возврат мёртвого хода в стадию (#2793): ход запустит
                // wakeup следующего тика по комменту-причине
                Ok(StallAct::TurnReturned) => out.turn_returned += 1,
                Ok(StallAct::ProbeFailed) => out.probe_failed += 1,
                // лимитная пауза учтена гейтом (out.limit_paused), сигнал
                // массовости — tick_loop (main.rs)
                Ok(StallAct::LimitPaused) => {}
                // компакция-тишина учтена гейтом (out.compaction_running)
                Ok(StallAct::CompactionRunning) => {}
                // ожидание ответа на вопрос роли учтено гейтом
                // (out.stall_question_pending) — пинг/эскалация не ходят
                Ok(StallAct::QuestionPending) => {}
                // обе Err-ветки — путь доставки: классифицированная потеря
                // маршрутизируется, прочие отказы логируются как раньше (#1288)
                Err(e) => {
                    self.stage_delivery_err(board, plan, task, active_now, ctx, out, e)
                        .await;
                }
            },
            Err(e) => {
                self.stage_delivery_err(board, plan, task, active_now, ctx, out, e)
                    .await;
            }
        }
    }

    /// Модель этапа для мягкого пинга (#1923): резолв живёт в
    /// `SpawnModels::for_stage`, здесь только подставка сложности задачи.
    /// Wakeup-пути зовут `for_stage` напрямую в `actions.rs`.
    pub(crate) fn stage_model(&self, slot: Slot, task: &Task) -> uwuwu_domain::SpawnModel {
        self.models.for_stage(slot, task.complexity())
    }

    pub(crate) fn log_action_failed(
        &self,
        out: &mut TickOutcome,
        task: &Task,
        e: UsecaseError,
    ) -> UsecaseError {
        tracing::error!(event = "action.failed", number = task.number(), error = %e, "Action failed");
        if e.is_executor_transport() {
            out.transport_losses += 1;
            out.transport_loss_rows.push(task.number());
        }
        e
    }
}
