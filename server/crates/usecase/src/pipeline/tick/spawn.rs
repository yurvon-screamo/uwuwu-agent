use super::*;

impl TickUseCase {
    /// Вердикт hold спавна слота (#1163 + #1263): слепой скан — hold без
    /// зрения; живая сессия семьи в env строки — hold до её финала. None —
    /// препятствий нет. Second source (sighting_known) — отдельная проверка
    /// вызывающего, сюда не входит.
    pub(crate) fn spawn_hold(
        &self,
        ctx: &RowContext<'_>,
        board: &BoardPlan,
        task: &Task,
        slot: Slot,
        now_ms: u64,
    ) -> Option<SpawnHold> {
        let Some(list) = ctx.sightings else {
            return Some(SpawnHold::BlindScan);
        };
        if spawn_guard(
            list,
            &board.env_dir(task.number()),
            slot,
            now_ms,
            crate::runtime_values::slot_session_live_ms(),
        ) == SpawnGuard::Hold
        {
            Some(SpawnHold::Live)
        } else {
            None
        }
    }

    /// Карта держателей стадий (#2007): сессия → слот + «вход ещё не
    /// доставлен». Правило порядка обеих ног вопросов: сначала стадийная
    /// доставка (граница дева/раунд-промпт/переход), потом вопрос/ответ.
    /// Маркеры читаются с привязкой к слоту-владельцу, как `stall_pass`:
    /// общий раунд-маркер ставится на входе в стадию и чужим переходом не
    /// гасится — «как есть» он молча съел бы вопрос на чужой строке.
    pub(crate) fn stage_holders(
        &self,
        rows: &[(usize, usize, &BoardPlan, Task)],
    ) -> HashMap<String, crate::pipeline::questions::StageHolder> {
        let mut holders: HashMap<String, crate::pipeline::questions::StageHolder> = HashMap::new();
        for (_, _, bp, task) in rows {
            let Some(slot) = task.stage_slot() else {
                continue;
            };
            let Some(session) = task.session_of(slot) else {
                continue;
            };
            let transition_pending = self
                .state
                .last_seen_status(&bp.board, task.number())
                .is_some_and(|seen| seen != task.status());
            let entry_pending = if slot == Slot::Dev {
                self.state.dev_boundary(&bp.board, task.number()).is_some()
            } else {
                (slot == Slot::Test || slot.is_review())
                    && self.state.round_reentry_pending(&bp.board, task.number())
            };
            holders
                .entry(session.to_string())
                .or_default()
                .add(slot, transition_pending || entry_pending);
        }
        holders
    }

    /// Плечо Spawn: анти-шторм, луп-гард, гард «одна живая», CUP-гейт
    /// с преемпшеном и исполнение разрешённого спавна. Отказы ветки
    /// изолированы построчно через `actions_failed`; ошибки наверх не
    /// пробрасываются (в отличие от плеча automerge).
    pub(crate) async fn spawn_branch(
        &self,
        view: &RowView<'_>,
        effects: &mut RowEffects<'_>,
        task: &Task,
        action: &Action,
        slot: Slot,
    ) {
        let Some(guard) = self.spawn_precheck(view, effects, task, slot).await else {
            return;
        };
        if self.apply_spawn_hold(view, effects, task, slot) {
            return;
        }
        // Peak-окно держит только этапы целевого провайдера (#1680):
        // модель слота уже известна из карты, остальные провайдеры
        // работают в окне. CUP и исключение High остаются в доменном gate.
        let complexity = task.complexity();
        let slot_model = self.models.for_stage(slot, complexity);
        // Пик-фолбэк алиаса (#2738): основная модель пикового
        // провайдера в окне заменяется фолбэком вместо ожидания —
        // простоя ревью-очередей в окно больше нет. Гейт/CUP ниже
        // считаются уже по эффективной модели.
        let in_peak = view.plan.policy.peak.holds(view.now);
        let peak_fallback = self
            .models
            .peak_fallback_for_stage(slot, complexity, in_peak);
        let effective_model = peak_fallback.clone().unwrap_or_else(|| slot_model.clone());
        let policy = crate::spawn_models::peak_policy_for_model(
            view.plan.policy,
            &effective_model,
            self.models.peak_provider(),
        );
        let high_bypass = crate::spawn_models::peak_high_bypass(slot);
        let mut gated = gate_with_high_bypass(
            task,
            action,
            policy,
            *effects.active_now,
            view.now,
            high_bypass,
        );
        if matches!(gated, Gate::HeldCup { .. })
            && view.plan.mode == Mode::Live
            && self
                .try_preempt(view.board, task, view.ctx, effects.active_now, effects.out)
                .await
        {
            gated = gate_with_high_bypass(
                task,
                action,
                policy,
                *effects.active_now,
                view.now,
                high_bypass,
            );
        }
        match gated {
            Gate::Allowed => {
                if let Some(fb) = &peak_fallback {
                    tracing::info!(
                        event = "spawn.peak_fallback",
                        number = task.number(),
                        slot = naming::slot_key(slot),
                        main = %format!("{}/{}", slot_model.model.provider(), slot_model.model.id()),
                        fallback = %format!("{}/{}", fb.model.provider(), fb.model.id()),
                        "Пик-окно: спавн этапа на фолбэк-модели алиаса вместо ожидания"
                    );
                }
                let attempt = SpawnAttempt {
                    slot,
                    guard,
                    model: peak_fallback,
                };
                self.dispatch_spawn(view, effects, task, &attempt).await;
            }
            Gate::HeldCup { active, cap } => {
                effects.out.held_cup += 1;
                tracing::info!(
                    event = "spawn.held_cup",
                    number = task.number(),
                    active,
                    cap,
                    // тир — по снапшоту строки (task_ref): очередь
                    // строилась до round_transition, клон мог сменить
                    // фасетку (возврат в Design с мёртвой ячейкой)
                    tier = if uwuwu_domain::is_continuation(view.task_ref) {
                        "continuation"
                    } else {
                        "new"
                    },
                    "Spawn held: CUP cap"
                );
            }
            Gate::DeferredPeak => {
                effects.out.deferred_peak += 1;
                tracing::info!(
                    event = "spawn.deferred_peak",
                    number = task.number(),
                    complexity = naming::complexity_name(complexity),
                    shift = complexity.tier_delta(),
                    alias = self.models.alias_for_stage(slot, complexity).as_str(),
                    model = %format!("{}/{}", slot_model.model.provider(), slot_model.model.id()),
                    "Spawn deferred: peak window"
                );
            }
        }
    }
}
