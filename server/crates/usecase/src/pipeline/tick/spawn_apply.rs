use super::*;

impl TickUseCase {
    /// Кулдаун слота и петля спавна: None — строка снята с тика
    /// (observed/attention_flagged уже учтены), Some — луп-гард для
    /// последующей записи кулдауна при разрешённом спавне.
    pub(crate) async fn spawn_precheck(
        &self,
        view: &RowView<'_>,
        effects: &mut RowEffects<'_>,
        task: &Task,
        slot: Slot,
    ) -> Option<SpawnLoop> {
        let cooldown_left = {
            let last = self
                .state
                .last_spawn_ms(&view.board.board, task.number(), slot);
            last.map(|ts| self.clock.now_ms().saturating_sub(ts))
                .unwrap_or(u64::MAX)
        };
        if cooldown_left < crate::runtime_values::spawn_cooldown_ms() {
            effects.out.observed += 1;
            return None;
        }
        // Attention-механика: >2 спавнов слота при неизменном
        // статусе = петля → Needs attention, конвейер бросает строку
        let mut guard = self
            .state
            .spawn_loop(&view.board.board, task.number(), slot)
            .map(|(status, repeats)| {
                let mut g = SpawnLoop::new(status);
                for _ in 0..repeats {
                    g.register_spawn(status);
                }
                g
            })
            .unwrap_or_else(|| SpawnLoop::new(task.status()));
        if guard.register_spawn(task.status()) != LoopOutcome::Escalate {
            return Some(guard);
        }
        effects.out.attention_flagged += 1;
        tracing::warn!(
            event = "spawn.loop_escalated",
            number = task.number(),
            slot = naming::slot_key(slot),
            "Spawn loop >2: Needs attention"
        );
        if view.plan.mode == Mode::Live {
            let _ = self
                .board
                .set_status(&view.board.board, task.number(), Status::NeedsAttention)
                .await;
            let _ = self
                .board
                .post_comment(
                    task.number(),
                    &format!(
                        "⚠︎ Spawn loop: the `{}` slot spawned >2 times without \
                             status progress ({:?}). The row moved to \
                             Needs attention — owner's triage.",
                        naming::slot_key(slot),
                        task.status()
                    ),
                )
                .await;
        }
        None
    }

    /// Гард «одна живая сессия на строку» (#1163) + зрение (#1263):
    /// сироты спавна, клеймы в гонке с тиком и невидимые ячейки не
    /// дублируют раунд; слепой скан — hold до восстановления списка.
    /// true — спавн удержан, счётчик и event уже записаны.
    pub(crate) fn apply_spawn_hold(
        &self,
        view: &RowView<'_>,
        effects: &mut RowEffects<'_>,
        task: &Task,
        slot: Slot,
    ) -> bool {
        match self.spawn_hold(view.ctx, view.board, task, slot, view.now_ms) {
            Some(SpawnHold::Live) => {
                effects.out.held_live += 1;
                tracing::info!(
                    event = "spawn.held_live_session",
                    number = task.number(),
                    slot = naming::slot_key(slot),
                    "Spawn held: живая сессия в env строки (second source #1163)"
                );
                true
            }
            Some(SpawnHold::BlindScan) => {
                effects.out.held_blind += 1;
                tracing::info!(
                    event = "spawn.held_blind_scan",
                    number = task.number(),
                    slot = naming::slot_key(slot),
                    "Spawn held: список исполнителя недоступен — спавн без зрения невозможен (#1263)"
                );
                true
            }
            None => false,
        }
    }

    /// Разрешённый гейтом спавн: observe-режим инкрементирует только
    /// `spawns_allowed`; live-ветка — сессия, кулдаун/луп-счётчик и ячейка.
    pub(crate) async fn dispatch_spawn(
        &self,
        view: &RowView<'_>,
        effects: &mut RowEffects<'_>,
        task: &Task,
        attempt: &SpawnAttempt,
    ) {
        effects.out.spawns_allowed += 1;
        if view.plan.mode != Mode::Live {
            return;
        }
        match self
            .spawn_stage(view.board, task, attempt.slot, attempt.model.clone())
            .await
        {
            Ok(session) => {
                self.record_spawn(view, effects, task, attempt, session)
                    .await
            }
            Err(e) if e.is_mcp_preflight() => {
                // Hold префлайта (#2519): сессия не создана, хода не было —
                // не провал действия: без actions_failed и без зарядки
                // луп-гварда/кулдауна; следующий тик повторит спавн.
                effects.out.held_mcp_preflight += 1;
                tracing::warn!(
                    event = "spawn.held_mcp_preflight",
                    number = task.number(),
                    slot = naming::slot_key(attempt.slot),
                    error = %e,
                    "Spawn held: префлайт MCP-авторизации отказал — сессия не создана, ретрай следующим тиком"
                );
            }
            Err(e) => {
                effects.out.actions_failed += 1;
                self.log_action_failed(effects.out, view.task_ref, e);
            }
        }
    }

    /// Успешный спавн: счётчик/кулдаун пишем только при реальном
    /// спавне (observe не накручивает петли, бюджетный отказ — не спавн).
    pub(crate) async fn record_spawn(
        &self,
        view: &RowView<'_>,
        effects: &mut RowEffects<'_>,
        task: &Task,
        attempt: &SpawnAttempt,
        session: String,
    ) {
        *effects.active_now += 1;
        self.state.set_spawn_loop(
            &view.board.board,
            task.number(),
            attempt.slot,
            attempt.guard.status(),
            attempt.guard.repeats(),
        );
        self.state.mark_spawn(
            &view.board.board,
            task.number(),
            attempt.slot,
            self.clock.now_ms(),
        );
        if let Err(e) = self
            .board
            .set_session(&view.board.board, task.number(), attempt.slot, &session)
            .await
        {
            effects.out.actions_failed += 1;
            // Сирота (#1163): сессия создана и запромпчена, ячейки нет —
            // гасим, иначе живой сеанс вне ячейки вечно держит гард.
            let _ = self
                .sessions
                .project(&view.board.project)
                .delete_session(&session)
                .await;
            self.log_action_failed(effects.out, view.task_ref, e);
        } else {
            effects.out.spawns_done += 1;
            // свежая сессия в ячейке — счётчик прошлой устарел (#1288)
            self.state
                .clear_lost_session(&view.board.board, task.number());
        }
    }
}
